//! Reflection: turn recent experience into traceable findings and proposals.
//!
//! Reflection never edits executable code, never grants tool access, never
//! changes its own policy and never loops into another agent. It reads a
//! bounded window, writes one run record, and (optionally) prepares ordinary
//! reviewable proposals.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Store;
use crate::error::Result;
use crate::knowledge::ProposalStatus;
use crate::models::{MemoryFilter, MemoryKind, VerificationStatus};
use crate::now_rfc3339;

use super::{terms, MemoryProposalKind, NewMemoryProposal, MAX_REFLECTION_MEMORIES};

/// What a reflection pass noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReflectionFindingKind {
    RecurringPattern,
    UnresolvedQuestion,
    KnowledgeGap,
    ProcedureReview,
    ConsolidationCandidate,
    DuplicateConcept,
    Contradiction,
    StaleKnowledge,
    OrganizationSuggestion,
}

impl ReflectionFindingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ReflectionFindingKind::RecurringPattern => "recurring_pattern",
            ReflectionFindingKind::UnresolvedQuestion => "unresolved_question",
            ReflectionFindingKind::KnowledgeGap => "knowledge_gap",
            ReflectionFindingKind::ProcedureReview => "procedure_review",
            ReflectionFindingKind::ConsolidationCandidate => "consolidation_candidate",
            ReflectionFindingKind::DuplicateConcept => "duplicate_concept",
            ReflectionFindingKind::Contradiction => "contradiction",
            ReflectionFindingKind::StaleKnowledge => "stale_knowledge",
            ReflectionFindingKind::OrganizationSuggestion => "organization_suggestion",
        }
    }
}

/// One traceable finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReflectionFinding {
    pub kind: ReflectionFindingKind,
    pub summary: String,
    /// Memories, working items or proposals that support the finding.
    pub evidence_ids: Vec<String>,
    pub score: f64,
    /// Proposal prepared for this finding, if any.
    pub proposal_id: Option<String>,
    /// `memory_proposal` or `consolidation_proposal`.
    pub proposal_kind: Option<String>,
}

/// Result of one bounded reflection run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReflectionReport {
    pub id: String,
    pub scope: String,
    pub window_start: Option<String>,
    pub window_end: Option<String>,
    pub status: String,
    pub findings: Vec<ReflectionFinding>,
    pub proposal_count: usize,
    pub created_at: String,
    pub completed_at: Option<String>,
}

const STOPWORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "that",
    "this",
    "with",
    "from",
    "was",
    "were",
    "have",
    "has",
    "had",
    "not",
    "are",
    "but",
    "you",
    "your",
    "our",
    "they",
    "their",
    "will",
    "would",
    "should",
    "แล้ว",
    "และ",
    "ที่",
    "ใน",
    "ของ",
    "คือ",
    "ได้",
    "มี",
    "ไม่",
    "ให้",
    "จาก",
    "กับ",
    "ว่า",
    "จะ",
    "เป็น",
    "การ",
    "ความ",
];

fn is_stopword(term: &str) -> bool {
    STOPWORDS.contains(&term)
}

fn finding(
    kind: ReflectionFindingKind,
    summary: impl Into<String>,
    evidence_ids: Vec<String>,
    score: f64,
) -> ReflectionFinding {
    ReflectionFinding {
        kind,
        summary: summary.into(),
        evidence_ids,
        score: score.clamp(0.0, 1.0),
        proposal_id: None,
        proposal_kind: None,
    }
}

/// Run one bounded reflection pass and persist its findings.
///
/// When `propose` is true, safe reviewable proposals are prepared for
/// consolidation candidates, exact duplicate groups, contradictions and stale
/// memories. Nothing is applied; applying remains a separate reviewed step.
pub fn reflect(
    store: &mut Store,
    scope: &str,
    propose: bool,
    requested_by: &str,
) -> Result<ReflectionReport> {
    let id = Uuid::new_v4().to_string();
    let started = now_rfc3339();
    store.conn.execute(
        "INSERT INTO reflection_runs (id, scope, status, created_at) \
         VALUES (?1, ?2, 'running', ?3)",
        params![id, scope, started],
    )?;

    let outcome = build_findings(store, scope, propose, requested_by);
    match outcome {
        Ok((window_start, window_end, findings)) => {
            let completed = now_rfc3339();
            let proposal_count = findings
                .iter()
                .filter(|finding| finding.proposal_id.is_some())
                .count();
            let findings_json = serde_json::to_string(&findings)?;
            store.conn.execute(
                "UPDATE reflection_runs SET status = 'completed', window_start = ?1, \
                 window_end = ?2, findings_json = ?3, proposal_count = ?4, \
                 completed_at = ?5 WHERE id = ?6",
                params![
                    window_start,
                    window_end,
                    findings_json,
                    proposal_count as i64,
                    completed,
                    id
                ],
            )?;
            store.append_audit(
                requested_by,
                "memory.reflect",
                "reflection",
                Some(&id),
                serde_json::json!({
                    "scope": scope,
                    "findings": findings.len(),
                    "proposals": proposal_count,
                }),
            )?;
            Ok(ReflectionReport {
                id,
                scope: scope.to_string(),
                window_start,
                window_end,
                status: "completed".to_string(),
                findings,
                proposal_count,
                created_at: started,
                completed_at: Some(completed),
            })
        }
        Err(error) => {
            store.conn.execute(
                "UPDATE reflection_runs SET status = 'failed', last_error = ?1 WHERE id = ?2",
                params![error.to_string(), id],
            )?;
            Err(error)
        }
    }
}

fn build_findings(
    store: &mut Store,
    _scope: &str,
    propose: bool,
    requested_by: &str,
) -> Result<(Option<String>, Option<String>, Vec<ReflectionFinding>)> {
    let now = now_rfc3339();
    let memories = store.list_memories(&MemoryFilter {
        include_archived: false,
        limit: MAX_REFLECTION_MEMORIES,
        ..MemoryFilter::default()
    })?;
    let window_start = memories
        .iter()
        .map(|memory| memory.created_at.clone())
        .min();
    let window_end = Some(now.clone());
    let mut findings = Vec::new();

    // 1. Recurring terms across recent memories.
    let mut term_counts: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    for memory in &memories {
        let unique: BTreeSet<String> = terms(&memory.content)
            .into_iter()
            .filter(|term| term.chars().count() > 3 && !is_stopword(term))
            .collect();
        for term in unique {
            let entry = term_counts.entry(term).or_insert((0, Vec::new()));
            entry.0 += 1;
            entry.1.push(memory.id.clone());
        }
    }
    let mut recurring: Vec<(usize, String, Vec<String>)> = term_counts
        .into_iter()
        .filter(|(_, (count, _))| *count >= 4)
        .map(|(term, (count, ids))| (count, term, ids))
        .collect();
    recurring.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (count, term, ids) in recurring.into_iter().take(5) {
        findings.push(finding(
            ReflectionFindingKind::RecurringPattern,
            format!("`{term}` recurs in {count} recent memories"),
            ids.into_iter().take(8).collect(),
            (count as f64 / 10.0).min(1.0),
        ));
    }

    // 2. Open questions and knowledge gaps from working memory.
    let mut question_stmt = store.conn.prepare(
        "SELECT id, content FROM working_items WHERE role = 'question' \
         AND (expires_at IS NULL OR expires_at > ?1) ORDER BY importance DESC, updated_at DESC \
         LIMIT 20",
    )?;
    let questions: Vec<(String, String)> = question_stmt
        .query_map([&now], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(question_stmt);
    for (item_id, question) in questions {
        findings.push(finding(
            ReflectionFindingKind::UnresolvedQuestion,
            format!("unresolved: {question}"),
            vec![item_id],
            0.6,
        ));
        let probe = terms(&question)
            .into_iter()
            .filter(|term| !is_stopword(term))
            .max_by_key(|term| term.chars().count());
        if let Some(probe) = probe {
            if store.search_memories(&probe, 1)?.is_empty() {
                findings.push(finding(
                    ReflectionFindingKind::KnowledgeGap,
                    format!("no stored knowledge matches `{probe}` from an open question"),
                    vec![question.clone()],
                    0.55,
                ));
            }
        }
    }

    // 3. Episodic consolidation candidates.
    let candidates = store.find_episodic_candidates(3)?;
    for candidate in candidates {
        let mut item = finding(
            ReflectionFindingKind::ConsolidationCandidate,
            format!(
                "{} related episodes could become semantic knowledge: {}",
                candidate.member_ids.len(),
                candidate.reasons.join("; ")
            ),
            candidate.member_ids.clone(),
            candidate.score,
        );
        if propose {
            let proposal = store.propose_episodic_synthesis(&candidate, requested_by)?;
            item.proposal_id = Some(proposal.id);
            item.proposal_kind = Some("memory_proposal".to_string());
        }
        findings.push(item);
    }

    // 4. Exact duplicate groups. The existing reviewed merge path owns these.
    for group in store.find_duplicate_memories()?.into_iter().take(3) {
        let mut ids: Vec<String> = group
            .memories
            .iter()
            .map(|memory| memory.id.clone())
            .collect();
        ids.sort();
        let target = ids[0].clone();
        let members: Vec<String> = ids.iter().skip(1).cloned().collect();
        let mut item = finding(
            ReflectionFindingKind::DuplicateConcept,
            format!(
                "{} memories normalize to the same content: {}",
                ids.len(),
                group.normalized.chars().take(80).collect::<String>()
            ),
            ids.clone(),
            0.8,
        );
        if propose {
            let already = store
                .list_consolidation_proposals(Some(ProposalStatus::Proposed), 50)?
                .into_iter()
                .any(|proposal| proposal.target_id == target);
            if !already {
                let proposal = store.propose_memory_consolidation(
                    &target,
                    &members,
                    "Reflection found memories with identical normalized content",
                    requested_by,
                )?;
                item.proposal_id = Some(proposal.id);
                item.proposal_kind = Some("consolidation_proposal".to_string());
            }
        }
        findings.push(item);
    }

    // 5. Contradictions.
    for contradiction in store.find_contradictions()?.into_iter().take(5) {
        let a = contradiction.memory_a.id.clone();
        let b = contradiction.memory_b.id.clone();
        let mut item = finding(
            ReflectionFindingKind::Contradiction,
            format!("possible contradiction: {}", contradiction.reason),
            vec![a.clone(), b.clone()],
            contradiction.score,
        );
        if propose {
            let (low, high) = if a <= b {
                (a.as_str(), b.as_str())
            } else {
                (b.as_str(), a.as_str())
            };
            let key = format!("reflect:contradicts:{low}:{high}");
            let proposal = store.create_memory_proposal(
                &NewMemoryProposal::new(
                    MemoryProposalKind::Link,
                    format!(
                        "Reflection found a possible contradiction: {}",
                        contradiction.reason
                    ),
                    requested_by,
                )
                .with_target(&a)
                .with_payload(serde_json::json!({
                    "to_memory_id": b,
                    "link_type": "contradicts",
                }))
                .with_confidence(contradiction.score)
                .with_idempotency_key(key),
            )?;
            item.proposal_id = Some(proposal.id);
            item.proposal_kind = Some("memory_proposal".to_string());
        }
        findings.push(item);
    }

    // 6. Stale knowledge: passed validity or already marked outdated.
    let mut stale = Vec::new();
    for memory in &memories {
        let expired = memory
            .valid_to
            .as_deref()
            .is_some_and(|end| end <= now.as_str());
        if expired || memory.verification == VerificationStatus::Outdated {
            stale.push(memory.clone());
        }
    }
    for memory in stale.into_iter().take(5) {
        let mut item = finding(
            ReflectionFindingKind::StaleKnowledge,
            format!(
                "memory is no longer current: {}",
                memory.content.chars().take(100).collect::<String>()
            ),
            vec![memory.id.clone()],
            0.7,
        );
        if propose && memory.archived_at.is_none() {
            let proposal = store.create_memory_proposal(
                &NewMemoryProposal::new(
                    MemoryProposalKind::Archive,
                    "Reflection found stale or outdated knowledge",
                    requested_by,
                )
                .with_target(&memory.id)
                .with_payload(serde_json::json!({ "expected_revision": memory.revision }))
                .with_idempotency_key(format!("reflect:stale:{}:{}", memory.id, memory.revision)),
            )?;
            item.proposal_id = Some(proposal.id);
            item.proposal_kind = Some("memory_proposal".to_string());
        }
        findings.push(item);
    }

    // 7. Procedure review.
    let procedures = store.list_memories(&MemoryFilter {
        kind: Some(MemoryKind::Procedural),
        include_archived: false,
        limit: 100,
        ..MemoryFilter::default()
    })?;
    for procedure in procedures.into_iter().take(5) {
        let needs_review = procedure.confidence < 0.5
            || matches!(
                procedure.verification,
                VerificationStatus::Outdated | VerificationStatus::Conflicting
            );
        if needs_review {
            findings.push(finding(
                ReflectionFindingKind::ProcedureReview,
                format!(
                    "procedure needs review (confidence {:.2}, {}): {}",
                    procedure.confidence,
                    procedure.verification,
                    procedure.content.chars().take(100).collect::<String>()
                ),
                vec![procedure.id],
                0.65,
            ));
        }
    }

    // 8. Organization suggestion: untagged recent knowledge.
    let untagged = memories
        .iter()
        .filter(|memory| memory.tags.is_empty())
        .count();
    if untagged >= 10 {
        findings.push(finding(
            ReflectionFindingKind::OrganizationSuggestion,
            format!("{untagged} recent memories have no tags; grouping would improve retrieval"),
            memories
                .iter()
                .filter(|memory| memory.tags.is_empty())
                .take(8)
                .map(|memory| memory.id.clone())
                .collect(),
            (untagged as f64 / 50.0).min(0.9),
        ));
    }

    findings.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.kind.as_str().cmp(b.kind.as_str()))
            .then_with(|| a.summary.cmp(&b.summary))
    });
    findings.truncate(50);
    Ok((window_start, window_end, findings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::NewMemory;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn reflection_is_traceable_and_only_proposes() {
        let mut store = store();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Episodic, "We chose SQLite for the local vault"),
                "user",
            )
            .unwrap();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Episodic, "SQLite chosen for the local vault"),
                "user",
            )
            .unwrap();
        let before = store.stats().unwrap().memories_total;
        let report = reflect(&mut store, "recent", true, "agent:test").unwrap();
        assert_eq!(report.status, "completed");
        assert!(!report.findings.is_empty());
        assert!(report
            .findings
            .iter()
            .any(|finding| finding.kind == ReflectionFindingKind::ConsolidationCandidate));
        // No memory was changed by reflection.
        assert_eq!(store.stats().unwrap().memories_total, before);
        // Findings are persisted.
        let stored: String = store
            .conn
            .query_row(
                "SELECT findings_json FROM reflection_runs WHERE id = ?1",
                [&report.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(stored.contains("consolidation_candidate"));
    }
}

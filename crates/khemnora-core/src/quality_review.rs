//! Reviewable memory-quality issues.
//!
//! This module turns the deterministic detectors that already exist
//! ([`crate::knowledge_integrity`]) into one stable issue list with a review
//! decision per issue. It never merges, rewrites or deletes a memory: a
//! decision only records that the user dismissed or resolved the issue, and
//! every decision is audited. Resolving means "I handled this", not "the
//! system changed the vault".

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::{audit, memory_sources_for, Store};
use crate::error::{KhemnoraError, Result};
use crate::knowledge::{jaccard, KnowledgeRelationKind};
use crate::knowledge_integrity::candidate_terms;
use crate::models::{link_type, MemoryFilter, MemoryLink, VerificationStatus};
use crate::now_rfc3339;

/// Upper bound on issues returned by one scan.
pub const MAX_QUALITY_ISSUES: usize = 500;
/// Upper bound on memories inspected for provenance issues.
pub const MAX_PROVENANCE_MEMORIES: usize = 1_000;

/// What kind of quality problem an issue represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityIssueKind {
    Duplicate,
    NearDuplicate,
    Contradiction,
    Outdated,
    Uncertain,
    WeakProvenance,
}

impl QualityIssueKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            QualityIssueKind::Duplicate => "duplicate",
            QualityIssueKind::NearDuplicate => "near_duplicate",
            QualityIssueKind::Contradiction => "contradiction",
            QualityIssueKind::Outdated => "outdated",
            QualityIssueKind::Uncertain => "uncertain",
            QualityIssueKind::WeakProvenance => "weak_provenance",
        }
    }
}

/// How strong the evidence is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityCertainty {
    /// Deterministic match (byte-identical or normalized-identical).
    Definite,
    /// Heuristic or model-assisted; needs a human decision.
    Candidate,
}

impl QualityCertainty {
    pub fn as_str(&self) -> &'static str {
        match self {
            QualityCertainty::Definite => "definite",
            QualityCertainty::Candidate => "candidate",
        }
    }
}

/// Human-facing classification of the relationship behind an issue.
///
/// This separates strong evidence from guesses: a newer memory is not
/// automatically treated as correct, and a different value is not a
/// contradiction without compatible scope, time and context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityAssessment {
    /// Byte- or normalization-identical memories.
    ExactDuplicate,
    /// Similar wording or claims; a human must decide.
    NearDuplicate,
    /// Incompatible assertions with overlapping time and compatible scope.
    ExplicitContradiction,
    /// Incompatible assertions with incomplete time, scope or unit evidence.
    PossibleContradiction,
    /// Older record may be replaced by a newer one; never assumed correct.
    PossibleSupersession,
    /// Different aspects that can both be true.
    Complementary,
    /// Not enough context to decide.
    Uncertain,
    /// Model-derived memory without an attached source.
    WeakProvenance,
}

impl QualityAssessment {
    pub fn as_str(&self) -> &'static str {
        match self {
            QualityAssessment::ExactDuplicate => "exact_duplicate",
            QualityAssessment::NearDuplicate => "near_duplicate",
            QualityAssessment::ExplicitContradiction => "explicit_contradiction",
            QualityAssessment::PossibleContradiction => "possible_contradiction",
            QualityAssessment::PossibleSupersession => "possible_supersession",
            QualityAssessment::Complementary => "complementary",
            QualityAssessment::Uncertain => "uncertain",
            QualityAssessment::WeakProvenance => "weak_provenance",
        }
    }
}

/// A user decision about one issue. Decisions never change memories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityDecisionStatus {
    /// Reviewed and judged a false positive.
    Dismissed,
    /// Reviewed and handled (edited, merged or accepted).
    Resolved,
}

impl QualityDecisionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            QualityDecisionStatus::Dismissed => "dismissed",
            QualityDecisionStatus::Resolved => "resolved",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "dismissed" => Ok(QualityDecisionStatus::Dismissed),
            "resolved" => Ok(QualityDecisionStatus::Resolved),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown quality decision status: {other}"
            ))),
        }
    }
}

/// One persisted review decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityDecision {
    pub issue_id: String,
    pub kind: String,
    pub memory_ids: Vec<String>,
    pub status: QualityDecisionStatus,
    pub note: Option<String>,
    pub actor: String,
    pub created_at: String,
    pub updated_at: String,
}

/// One detected issue, with its decision when one exists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityIssue {
    /// Stable across scans while the underlying memories keep the same ids.
    pub id: String,
    pub kind: QualityIssueKind,
    pub certainty: QualityCertainty,
    /// What relationship the evidence supports, separate from the issue kind.
    pub assessment: QualityAssessment,
    /// 0..1; 1.0 for deterministic matches.
    pub confidence: f64,
    pub memory_ids: Vec<String>,
    pub claim_ids: Vec<String>,
    pub title: String,
    pub explanation: String,
    /// Human-readable evidence: reasons, shared terms, source references.
    pub evidence: Vec<String>,
    pub decision: Option<QualityDecision>,
}

impl QualityIssue {
    pub fn is_open(&self) -> bool {
        self.decision.is_none()
    }
}

impl QualityDecision {
    /// True when this decision was produced by recording a supersession.
    ///
    /// The link itself remains the source of truth; this only lets a surface
    /// offer to undo what it recorded.
    pub fn is_supersession(&self) -> bool {
        self.note
            .as_deref()
            .is_some_and(|note| note.starts_with("Superseded by "))
    }
}

/// Bounds for one quality scan.
#[derive(Debug, Clone, PartialEq)]
pub struct QualityScanOptions {
    pub near_duplicate_threshold: f64,
    /// Per-detector and total issue bound.
    pub limit: usize,
    pub include_claims: bool,
    pub include_provenance: bool,
    /// Include issues already dismissed or resolved.
    pub include_decided: bool,
}

impl Default for QualityScanOptions {
    fn default() -> Self {
        Self {
            near_duplicate_threshold: 0.6,
            limit: 200,
            include_claims: true,
            include_provenance: true,
            include_decided: false,
        }
    }
}

/// Counts and bounds for one scan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityScanReport {
    pub issues: Vec<QualityIssue>,
    /// Open issues detected, even when the list is truncated.
    pub open_total: usize,
    pub duplicate_groups: usize,
    pub near_pairs: usize,
    pub claim_pairs: usize,
    pub provenance_memories: usize,
    /// True when `limit` cut the issue list.
    pub bounded: bool,
    pub by_kind: BTreeMap<String, usize>,
}

impl QualityScanReport {
    /// Open issues detected, including ones beyond the returned page.
    pub fn open_count(&self) -> usize {
        self.open_total
    }
}

/// How a neighbouring memory relates to the inspected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelatedKnowledgeKind {
    /// The same fact, possibly worded differently.
    SameFact,
    /// Similar wording or claims; a human must decide.
    Overlapping,
    /// Different aspects of one topic that can both be true.
    Complementary,
    /// The stored claims cannot both be true as written.
    PossibleConflict,
    /// One record may replace another; never assumed correct.
    PossibleSupersession,
    /// Shared entity, tag or vocabulary without a stronger relation.
    SharedTopic,
    /// Related, but the available text is not enough to classify it.
    Uncertain,
}

impl RelatedKnowledgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            RelatedKnowledgeKind::SameFact => "same_fact",
            RelatedKnowledgeKind::Overlapping => "overlapping",
            RelatedKnowledgeKind::Complementary => "complementary",
            RelatedKnowledgeKind::PossibleConflict => "possible_conflict",
            RelatedKnowledgeKind::PossibleSupersession => "possible_supersession",
            RelatedKnowledgeKind::SharedTopic => "shared_topic",
            RelatedKnowledgeKind::Uncertain => "uncertain",
        }
    }

    /// Higher wins when the same memory is reached through several signals.
    fn strength(&self) -> u8 {
        match self {
            RelatedKnowledgeKind::SameFact => 7,
            RelatedKnowledgeKind::PossibleConflict => 6,
            RelatedKnowledgeKind::PossibleSupersession => 5,
            RelatedKnowledgeKind::Complementary => 4,
            RelatedKnowledgeKind::Overlapping => 3,
            RelatedKnowledgeKind::Uncertain => 2,
            RelatedKnowledgeKind::SharedTopic => 1,
        }
    }
}

/// One read-only relationship candidate around a memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedKnowledge {
    pub memory_id: String,
    pub kind: String,
    pub relation: RelatedKnowledgeKind,
    pub certainty: QualityCertainty,
    /// 0..1 hint from the strongest signal; not a calibrated probability.
    pub confidence: f64,
    /// Short prefix of the neighbour's content, for orientation only.
    pub excerpt: String,
    pub created_at: String,
    pub evidence: Vec<String>,
    pub claim_ids: Vec<String>,
}

/// One page of related knowledge plus coverage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedKnowledgeReport {
    pub rows: Vec<RelatedKnowledge>,
    /// Memories inspected by this pass.
    pub scanned: usize,
    /// True when the vault has more memories than the bounded scan covered.
    pub bounded: bool,
    /// Candidates found before pagination.
    pub classified: usize,
    pub offset: usize,
    /// Deterministic overview of the inspected record and its neighbours.
    pub digest: crate::topic_summary::TopicDigest,
    /// Maximum memories one pass can inspect.
    #[serde(default)]
    pub scan_limit: usize,
    /// Active memories in the vault when this page was built.
    #[serde(default)]
    pub available: usize,
    /// Active memories the bounded scan did not inspect.
    #[serde(default)]
    pub omitted: usize,
    /// Offset for the next page, when more candidates exist.
    #[serde(default)]
    pub next_offset: Option<usize>,
    /// Fingerprint of the full ranked candidate list. Pass it to the next
    /// request to detect a changed vault instead of appending a shifted page.
    #[serde(default)]
    pub snapshot: String,
    /// True when the caller expected a different snapshot: this page is still
    /// correct for the current data, but it may not continue the older list.
    #[serde(default)]
    pub changed: bool,
}

impl Store {
    /// Detect quality issues without changing anything.
    ///
    /// The scan is bounded and deterministic for a fixed vault. Stored review
    /// decisions are attached to matching issues; decided issues are omitted
    /// unless `options.include_decided`.
    pub fn scan_quality_issues(&self, options: &QualityScanOptions) -> Result<QualityScanReport> {
        if !(0.0..=1.0).contains(&options.near_duplicate_threshold) {
            return Err(KhemnoraError::Invalid(
                "near-duplicate threshold must be between 0 and 1".to_string(),
            ));
        }
        let limit = options.limit.clamp(1, MAX_QUALITY_ISSUES);
        let decisions: HashMap<String, QualityDecision> = self
            .quality_decisions()?
            .into_iter()
            .map(|decision| (decision.issue_id.clone(), decision))
            .collect();

        let mut issues: Vec<QualityIssue> = Vec::new();
        let mut seen_pairs: HashSet<(String, String)> = HashSet::new();

        let exact = self.find_exact_duplicate_groups(limit)?;
        let duplicate_groups = exact.len();
        for group in &exact {
            let ids = pair_ids(&group.memories);
            remember_pairs(&ids, &mut seen_pairs);
            issues.push(QualityIssue {
                id: format!("duplicate:{}", ids.join(",")),
                kind: QualityIssueKind::Duplicate,
                certainty: QualityCertainty::Definite,
                assessment: QualityAssessment::ExactDuplicate,
                confidence: 1.0,
                memory_ids: ids.clone(),
                claim_ids: Vec::new(),
                title: format!("{} identical memories", ids.len()),
                explanation: "These memories have byte-identical content.".to_string(),
                evidence: vec![format!("normalized key: {}", group.normalized)],
                decision: None,
            });
        }

        let normalized = self.find_normalized_duplicate_groups(limit)?;
        for group in &normalized {
            let ids = pair_ids(&group.memories);
            remember_pairs(&ids, &mut seen_pairs);
            issues.push(QualityIssue {
                id: format!("normalized:{}", ids.join(",")),
                kind: QualityIssueKind::Duplicate,
                certainty: QualityCertainty::Definite,
                assessment: QualityAssessment::ExactDuplicate,
                confidence: 0.95,
                memory_ids: ids.clone(),
                claim_ids: Vec::new(),
                title: format!("{} memories differ only in formatting", ids.len()),
                explanation: "Content is identical after Unicode and punctuation \
                              normalization."
                    .to_string(),
                evidence: vec![format!("normalized key: {}", group.normalized)],
                decision: None,
            });
        }

        let near = self.find_near_duplicate_candidates(options.near_duplicate_threshold, limit)?;
        let near_pairs = near.len();
        for pair in &near {
            let key = ordered_pair(&pair.memory_a.id, &pair.memory_b.id);
            if seen_pairs.contains(&key) {
                continue;
            }
            seen_pairs.insert(key);
            let ids = vec![pair.memory_a.id.clone(), pair.memory_b.id.clone()];
            let mut evidence = pair.reasons.clone();
            if !pair.shared_terms.is_empty() {
                evidence.push(format!("shared terms: {}", pair.shared_terms.join(", ")));
            }
            issues.push(QualityIssue {
                id: format!("near_duplicate:{}", ids.join(",")),
                kind: QualityIssueKind::NearDuplicate,
                certainty: QualityCertainty::Candidate,
                assessment: QualityAssessment::NearDuplicate,
                confidence: pair.similarity,
                memory_ids: ids,
                claim_ids: Vec::new(),
                title: "Similar memories".to_string(),
                explanation: format!(
                    "Content similarity {:.2}; review before merging.",
                    pair.similarity
                ),
                evidence,
                decision: None,
            });
        }

        let mut claim_pairs = 0;
        if options.include_claims {
            let claims = self.analyze_claim_relations(limit)?;
            claim_pairs = claims.len();
            for candidate in &claims {
                let Some(issue) = claim_issue(candidate) else {
                    continue;
                };
                issues.push(issue);
            }
        }

        let mut provenance_memories = 0;
        if options.include_provenance {
            let memories = self.list_memories(&MemoryFilter {
                limit: MAX_PROVENANCE_MEMORIES,
                ..Default::default()
            })?;
            provenance_memories = memories.len();
            let ids: Vec<String> = memories.iter().map(|memory| memory.id.clone()).collect();
            let sources = memory_sources_for(&self.conn, &ids)?;
            for memory in &memories {
                let model_derived = matches!(
                    memory.verification,
                    VerificationStatus::AiGenerated | VerificationStatus::Inference
                );
                let has_source = sources
                    .get(&memory.id)
                    .map(|entries| !entries.is_empty())
                    .unwrap_or(false);
                if model_derived && !has_source {
                    issues.push(QualityIssue {
                        id: format!("weak_provenance:{}", memory.id),
                        kind: QualityIssueKind::WeakProvenance,
                        certainty: QualityCertainty::Candidate,
                        assessment: QualityAssessment::WeakProvenance,
                        confidence: 0.5,
                        memory_ids: vec![memory.id.clone()],
                        claim_ids: Vec::new(),
                        title: "Model-derived memory without a source".to_string(),
                        explanation: "This memory was produced by a model but has no \
                                      attached source document. Confirm or dismiss it."
                            .to_string(),
                        evidence: vec![format!("verification: {}", memory.verification.as_str())],
                        decision: None,
                    });
                }
            }
        }

        // Stable order: kind, then id.
        issues.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
        let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
        let mut kept = Vec::new();
        for mut issue in issues {
            issue.decision = decisions.get(&issue.id).cloned();
            if issue.decision.is_some() && !options.include_decided {
                continue;
            }
            *by_kind.entry(issue.kind.as_str().to_string()).or_insert(0) += 1;
            kept.push(issue);
        }
        let bounded = kept.len() > limit;
        let open_total = kept.iter().filter(|issue| issue.is_open()).count();
        kept.truncate(limit);

        Ok(QualityScanReport {
            issues: kept,
            open_total,
            duplicate_groups,
            near_pairs,
            claim_pairs,
            provenance_memories,
            bounded,
            by_kind,
        })
    }

    /// Memories around one record, classified from stored text, entities,
    /// tags and claims.
    ///
    /// Read-only and bounded: it never calls a model and never writes. The
    /// result is advisory; a `possible_conflict` or `possible_supersession` is a
    /// reason to review, not a verdict.
    pub fn related_knowledge(
        &self,
        memory_id: &str,
        limit: usize,
    ) -> Result<Vec<RelatedKnowledge>> {
        Ok(self.related_knowledge_page(memory_id, limit, 0)?.rows)
    }

    /// One page of related knowledge plus what the analysis covered.
    ///
    /// Claims are analyzed only around this memory, and the memory scan is
    /// bounded. `bounded` says the vault was larger than the scan, so a missing
    /// relation is not proof that none exists.
    pub fn related_knowledge_page(
        &self,
        memory_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<RelatedKnowledgeReport> {
        self.related_knowledge_page_checked(memory_id, limit, offset, None)
    }

    /// One page plus snapshot checking across requests.
    ///
    /// The ranking is a total order, so offsets are stable for an unchanged
    /// vault. If data changes between pages, the returned `snapshot` differs
    /// from `expected_snapshot` and `changed` is true: the caller should restart
    /// from offset 0 instead of appending rows that may duplicate or skip.
    pub fn related_knowledge_page_checked(
        &self,
        memory_id: &str,
        limit: usize,
        offset: usize,
        expected_snapshot: Option<&str>,
    ) -> Result<RelatedKnowledgeReport> {
        let target = self
            .get_memory(memory_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id}")))?;
        let limit = limit.clamp(1, 50);
        let memories = self.list_memories(&MemoryFilter {
            include_archived: false,
            limit: MAX_PROVENANCE_MEMORIES,
            ..Default::default()
        })?;
        let total_memories: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE archived_at IS NULL",
            [],
            |row| row.get(0),
        )?;
        let bounded = memories.len() < total_memories as usize;

        // Entities shared with the target, grouped by the other memory.
        let mut shared_entities: HashMap<String, Vec<String>> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT me.memory_id, e.name FROM memory_entities me \
                 JOIN entities e ON e.id = me.entity_id \
                 WHERE me.entity_id IN \
                     (SELECT entity_id FROM memory_entities WHERE memory_id = ?1) \
                   AND me.memory_id != ?1 ORDER BY e.name LIMIT 1000",
            )?;
            let rows = stmt.query_map([memory_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, name) = row?;
                shared_entities.entry(id).or_default().push(name);
            }
        }

        // Claim relations, keyed by the other memory in each pair.
        let mut claim_signals: HashMap<
            String,
            (RelatedKnowledgeKind, f64, Vec<String>, Vec<String>),
        > = HashMap::new();
        for candidate in self.analyze_claim_relations_for_memory(memory_id, MAX_QUALITY_ISSUES)? {
            let (left, right) = (&candidate.left, &candidate.right);
            let other = match (&left.memory_id, &right.memory_id) {
                (Some(a), Some(b)) if a == memory_id && b != memory_id => b.clone(),
                (Some(a), Some(b)) if b == memory_id && a != memory_id => a.clone(),
                _ => continue,
            };
            let relation = match candidate.relation {
                KnowledgeRelationKind::Duplicate | KnowledgeRelationKind::NormalizedDuplicate => {
                    RelatedKnowledgeKind::SameFact
                }
                KnowledgeRelationKind::NearDuplicate => RelatedKnowledgeKind::Overlapping,
                KnowledgeRelationKind::Contradicts => RelatedKnowledgeKind::PossibleConflict,
                KnowledgeRelationKind::Supersedes => RelatedKnowledgeKind::PossibleSupersession,
                KnowledgeRelationKind::TemporallyDistinct => {
                    if candidate.object_compatible && candidate.polarity_compatible {
                        RelatedKnowledgeKind::Complementary
                    } else {
                        RelatedKnowledgeKind::PossibleSupersession
                    }
                }
                KnowledgeRelationKind::Related => RelatedKnowledgeKind::Complementary,
                KnowledgeRelationKind::Uncertain => {
                    if !candidate.object_compatible || !candidate.polarity_compatible {
                        // Different assertion, unknown validity: review it as a
                        // possible conflict instead of hiding it as uncertain.
                        RelatedKnowledgeKind::PossibleConflict
                    } else {
                        RelatedKnowledgeKind::Uncertain
                    }
                }
            };
            let mut evidence = candidate.reasons.clone();
            evidence.push(format!(
                "claim A: {} {} {} (valid {}..{})",
                left.subject_text,
                left.predicate,
                left.object_text,
                left.valid.from.as_deref().unwrap_or("?"),
                left.valid.to.as_deref().unwrap_or("?")
            ));
            evidence.push(format!(
                "claim B: {} {} {} (valid {}..{})",
                right.subject_text,
                right.predicate,
                right.object_text,
                right.valid.from.as_deref().unwrap_or("?"),
                right.valid.to.as_deref().unwrap_or("?")
            ));
            let claim_ids = vec![left.id.clone(), right.id.clone()];
            let entry = (relation, candidate.score, evidence, claim_ids);
            match claim_signals.get(&other) {
                Some((existing, score, _, _))
                    if existing.strength() > relation.strength()
                        || (existing.strength() == relation.strength()
                            && score >= &candidate.score) => {}
                _ => {
                    claim_signals.insert(other, entry);
                }
            }
        }

        let target_terms = candidate_terms(&target.content);
        let target_content = target
            .content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut found: HashMap<String, RelatedKnowledge> = HashMap::new();
        for memory in memories.iter().filter(|memory| memory.id != memory_id) {
            if memory.content.trim().is_empty() {
                continue;
            }
            let entities = shared_entities.get(&memory.id).cloned().unwrap_or_default();
            let shared_tags: Vec<String> = target
                .tags
                .iter()
                .filter(|tag| memory.tags.contains(tag))
                .cloned()
                .collect();
            let terms = candidate_terms(&memory.content);
            let similarity = jaccard(&target_terms, &terms);
            let same_text = memory
                .content
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .eq_ignore_ascii_case(&target_content);

            let claim = claim_signals.get(&memory.id);
            let (relation, confidence, mut evidence, claim_ids) = match claim {
                Some((relation, score, claim_evidence, claim_ids)) => {
                    (*relation, *score, claim_evidence.clone(), claim_ids.clone())
                }
                None if same_text => (
                    RelatedKnowledgeKind::SameFact,
                    1.0,
                    vec!["content is identical after whitespace normalization".to_string()],
                    Vec::new(),
                ),
                None if similarity >= 0.6 => (
                    RelatedKnowledgeKind::Overlapping,
                    similarity,
                    vec![format!("term overlap {similarity:.2}")],
                    Vec::new(),
                ),
                None if !entities.is_empty() => (
                    RelatedKnowledgeKind::SharedTopic,
                    (0.35 + 0.05 * entities.len() as f64).min(0.6),
                    vec![format!("shared entities: {}", entities.join(", "))],
                    Vec::new(),
                ),
                None if !shared_tags.is_empty() && similarity >= 0.2 => (
                    RelatedKnowledgeKind::SharedTopic,
                    0.35,
                    vec![format!("shared tags: {}", shared_tags.join(", "))],
                    Vec::new(),
                ),
                None if similarity >= 0.3 => (
                    RelatedKnowledgeKind::SharedTopic,
                    similarity * 0.6,
                    vec![format!("term overlap {similarity:.2}")],
                    Vec::new(),
                ),
                None => continue,
            };
            if !shared_tags.is_empty() {
                evidence.push(format!("shared tags: {}", shared_tags.join(", ")));
            }
            if !entities.is_empty() && claim.is_some() {
                evidence.push(format!("shared entities: {}", entities.join(", ")));
            }
            evidence.push(format!(
                "created {} vs {}",
                target.created_at.get(..10).unwrap_or(&target.created_at),
                memory.created_at.get(..10).unwrap_or(&memory.created_at)
            ));
            let candidate = RelatedKnowledge {
                memory_id: memory.id.clone(),
                kind: memory.kind.as_str().to_string(),
                relation,
                certainty: if relation == RelatedKnowledgeKind::SameFact
                    && same_text
                    && claim.is_none()
                {
                    QualityCertainty::Definite
                } else {
                    QualityCertainty::Candidate
                },
                confidence: confidence.clamp(0.0, 1.0),
                excerpt: crate::ai::truncate_chars(&memory.content, 160),
                created_at: memory.created_at.clone(),
                evidence,
                claim_ids,
            };
            found
                .entry(memory.id.clone())
                .and_modify(|existing| {
                    let better = candidate.relation.strength() > existing.relation.strength()
                        || (candidate.relation.strength() == existing.relation.strength()
                            && candidate.confidence > existing.confidence);
                    if better {
                        *existing = candidate.clone();
                    }
                })
                .or_insert(candidate);
        }

        let mut rows: Vec<RelatedKnowledge> = found.into_values().collect();
        rows.sort_by(|a, b| {
            b.relation
                .strength()
                .cmp(&a.relation.strength())
                .then_with(|| b.confidence.total_cmp(&a.confidence))
                .then_with(|| a.memory_id.cmp(&b.memory_id))
        });
        let classified = rows.len();
        let by_id: HashMap<&str, &crate::models::Memory> = memories
            .iter()
            .map(|memory| (memory.id.as_str(), memory))
            .collect();
        let group: Vec<crate::models::Memory> = rows
            .iter()
            .filter_map(|row| {
                by_id
                    .get(row.memory_id.as_str())
                    .map(|memory| (*memory).clone())
            })
            .collect();
        let conflicts: Vec<String> = rows
            .iter()
            .filter(|row| {
                matches!(
                    row.relation,
                    RelatedKnowledgeKind::PossibleConflict
                        | RelatedKnowledgeKind::PossibleSupersession
                )
            })
            .map(|row| row.memory_id.clone())
            .collect();
        let digest = crate::topic_summary::topic_digest(
            &crate::topic_summary::first_sentence(&target.content, 80),
            &group,
            &conflicts,
            10,
        );
        let snapshot = candidate_snapshot(&rows);
        let changed = expected_snapshot.is_some_and(|expected| expected != snapshot);
        let next_offset = offset.checked_add(limit).filter(|next| *next < classified);
        let rows = rows.into_iter().skip(offset).take(limit).collect();
        Ok(RelatedKnowledgeReport {
            rows,
            scanned: memories.len(),
            bounded,
            classified,
            offset,
            digest,
            scan_limit: MAX_PROVENANCE_MEMORIES,
            available: total_memories.max(0) as usize,
            omitted: (total_memories.max(0) as usize).saturating_sub(memories.len()),
            next_offset,
            snapshot,
            changed,
        })
    }

    /// Record that one memory is superseded by a newer one.
    ///
    /// This is an explicit user action: it stores a `supersedes` link from the
    /// newer memory to the older one and resolves the review issue with a note.
    /// Neither memory is edited, archived or deleted, so the old record stays
    /// readable and its history is preserved.
    #[allow(clippy::too_many_arguments)]
    pub fn record_supersession(
        &mut self,
        issue_id: &str,
        kind: QualityIssueKind,
        memory_ids: &[String],
        superseded_id: &str,
        newer_id: &str,
        note: Option<&str>,
        actor: &str,
    ) -> Result<QualityDecision> {
        if superseded_id == newer_id {
            return Err(KhemnoraError::Invalid(
                "a memory cannot supersede itself".to_string(),
            ));
        }
        for id in [superseded_id, newer_id] {
            if !memory_ids.iter().any(|member| member == id) {
                return Err(KhemnoraError::Invalid(format!(
                    "memory {id} is not part of issue {issue_id}"
                )));
            }
            if self.get_memory(id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {id}")));
            }
        }
        self.link_memories(
            newer_id,
            superseded_id,
            crate::models::link_type::SUPERSEDES,
            actor,
        )?;
        let summary = match note.map(str::trim).filter(|note| !note.is_empty()) {
            Some(note) => format!("Superseded by {newer_id}: {note}"),
            None => format!("Superseded by {newer_id}"),
        };
        self.record_quality_decision(
            issue_id,
            kind,
            memory_ids,
            QualityDecisionStatus::Resolved,
            Some(&summary),
            actor,
        )
    }

    /// The `supersedes` link between an issue's memories, when one exists.
    pub fn supersession_link_for_issue(
        &self,
        issue_id: &str,
        near_duplicate_threshold: f64,
    ) -> Result<Option<MemoryLink>> {
        let issue = self.quality_issue(issue_id, near_duplicate_threshold)?;
        for id in &issue.memory_ids {
            for link in self.memory_links(id)? {
                if link.link_type == link_type::SUPERSEDES
                    && issue.memory_ids.contains(&link.from_memory_id)
                    && issue.memory_ids.contains(&link.to_memory_id)
                {
                    return Ok(Some(link));
                }
            }
        }
        Ok(None)
    }

    /// Remove a recorded supersession link and reopen the issue.
    ///
    /// The memories are not touched: only the relationship row and the review
    /// decision are removed, both with audit entries.
    pub fn undo_supersession(
        &mut self,
        issue_id: &str,
        near_duplicate_threshold: f64,
        actor: &str,
    ) -> Result<MemoryLink> {
        let link = self
            .supersession_link_for_issue(issue_id, near_duplicate_threshold)?
            .ok_or_else(|| {
                KhemnoraError::NotFound(format!(
                    "no supersedes link between the memories of issue {issue_id}"
                ))
            })?;
        self.unlink_memories(
            &link.from_memory_id,
            &link.to_memory_id,
            &link.link_type,
            actor,
        )?;
        self.clear_quality_decision(issue_id, actor)?;
        Ok(link)
    }

    /// One current issue by id, re-derived from the vault.
    pub fn quality_issue(
        &self,
        issue_id: &str,
        near_duplicate_threshold: f64,
    ) -> Result<QualityIssue> {
        if !(0.0..=1.0).contains(&near_duplicate_threshold) {
            return Err(KhemnoraError::Invalid(
                "near-duplicate threshold must be between 0 and 1".to_string(),
            ));
        }
        let report = self.scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold,
            include_decided: true,
            ..Default::default()
        })?;
        report
            .issues
            .into_iter()
            .find(|issue| issue.id == issue_id)
            .ok_or_else(|| {
                KhemnoraError::NotFound(format!(
                    "quality issue {issue_id}; rescan to get current ids"
                ))
            })
    }

    /// One current issue by id, re-derived from the vault, plus its two
    /// memories. Used by explicit AI comparison; the caller can drop the vault
    /// lock before running inference on the returned values.
    pub fn quality_pair_memories(
        &self,
        issue_id: &str,
        near_duplicate_threshold: f64,
    ) -> Result<(QualityIssue, crate::models::Memory, crate::models::Memory)> {
        let issue = self.quality_issue(issue_id, near_duplicate_threshold)?;
        if issue.memory_ids.len() != 2 {
            return Err(KhemnoraError::Invalid(format!(
                "quality issue {issue_id} does not reference exactly two memories \
                 ({} found); repeat the scan to see current data",
                issue.memory_ids.len()
            )));
        }
        let left = self
            .get_memory(&issue.memory_ids[0])?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", issue.memory_ids[0])))?;
        let right = self
            .get_memory(&issue.memory_ids[1])?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", issue.memory_ids[1])))?;
        Ok((issue, left, right))
    }

    /// All persisted quality decisions, newest first.
    pub fn quality_decisions(&self) -> Result<Vec<QualityDecision>> {
        let mut stmt = self.conn.prepare(
            "SELECT issue_id, kind, memory_ids, status, note, actor, created_at, updated_at \
             FROM memory_quality_decisions ORDER BY updated_at DESC, issue_id",
        )?;
        let rows = stmt.query_map([], read_decision_row)?;
        let mut decisions = Vec::new();
        for row in rows {
            decisions.push(row?.into_decision()?);
        }
        Ok(decisions)
    }

    /// One decision, if recorded.
    pub fn quality_decision(&self, issue_id: &str) -> Result<Option<QualityDecision>> {
        let row: Option<RawDecision> = self
            .conn
            .query_row(
                "SELECT issue_id, kind, memory_ids, status, note, actor, created_at, updated_at \
                 FROM memory_quality_decisions WHERE issue_id = ?1",
                params![issue_id],
                read_decision_row,
            )
            .optional()?;
        row.map(|row| row.into_decision()).transpose()
    }

    /// Record or replace a review decision. The vault's memories are untouched.
    pub fn record_quality_decision(
        &mut self,
        issue_id: &str,
        kind: QualityIssueKind,
        memory_ids: &[String],
        status: QualityDecisionStatus,
        note: Option<&str>,
        actor: &str,
    ) -> Result<QualityDecision> {
        if issue_id.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "quality issue id cannot be empty".to_string(),
            ));
        }
        let memory_ids = serde_json::to_string(memory_ids)
            .map_err(|error| KhemnoraError::Invalid(format!("memory ids: {error}")))?;
        let now = now_rfc3339();
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO memory_quality_decisions \
                 (issue_id, kind, memory_ids, status, note, actor, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7) \
             ON CONFLICT(issue_id) DO UPDATE SET \
                 status = excluded.status, note = excluded.note, actor = excluded.actor, \
                 updated_at = excluded.updated_at",
            params![
                issue_id,
                kind.as_str(),
                memory_ids,
                status.as_str(),
                note,
                actor,
                now
            ],
        )?;
        audit(
            &tx,
            actor,
            "memory.quality.decision",
            "memory_quality_issue",
            Some(issue_id),
            serde_json::json!({ "kind": kind.as_str(), "status": status.as_str() }),
        )?;
        tx.commit()?;
        self.quality_decision(issue_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("quality decision {issue_id}")))
    }

    /// Remove a decision so the issue is open again.
    pub fn clear_quality_decision(&mut self, issue_id: &str, actor: &str) -> Result<bool> {
        let tx = self.transaction()?;
        let removed = tx.execute(
            "DELETE FROM memory_quality_decisions WHERE issue_id = ?1",
            params![issue_id],
        )?;
        if removed > 0 {
            audit(
                &tx,
                actor,
                "memory.quality.decision.clear",
                "memory_quality_issue",
                Some(issue_id),
                serde_json::json!({}),
            )?;
        }
        tx.commit()?;
        Ok(removed > 0)
    }
}

/// Row read in two steps so JSON parsing can return a typed error.
struct RawDecision {
    issue_id: String,
    kind: String,
    memory_ids: String,
    status: String,
    note: Option<String>,
    actor: String,
    created_at: String,
    updated_at: String,
}

impl RawDecision {
    fn into_decision(self) -> Result<QualityDecision> {
        let memory_ids: Vec<String> = serde_json::from_str(&self.memory_ids).map_err(|error| {
            KhemnoraError::Invalid(format!("stored quality memory ids: {error}"))
        })?;
        Ok(QualityDecision {
            issue_id: self.issue_id,
            kind: self.kind,
            memory_ids,
            status: QualityDecisionStatus::parse(&self.status)?,
            note: self.note,
            actor: self.actor,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

fn read_decision_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawDecision> {
    Ok(RawDecision {
        issue_id: row.get(0)?,
        kind: row.get(1)?,
        memory_ids: row.get(2)?,
        status: row.get(3)?,
        note: row.get(4)?,
        actor: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// Stable fingerprint of the ranked candidate list.
///
/// Ids, relations and confidence bits are hashed in rank order with FNV-1a, so
/// a page request can tell whether the list it continues is still the same.
fn candidate_snapshot(rows: &[RelatedKnowledge]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for row in rows {
        feed(row.memory_id.as_bytes());
        feed(b"\n");
        feed(row.relation.as_str().as_bytes());
        feed(b"\n");
        feed(&row.confidence.to_bits().to_le_bytes());
        feed(b"\n");
    }
    format!("{hash:016x}")
}

fn pair_ids(memories: &[crate::models::Memory]) -> Vec<String> {
    let mut ids: Vec<String> = memories.iter().map(|memory| memory.id.clone()).collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Record every pair inside one duplicate group so the near-duplicate pass
/// does not report the same relationship again.
fn remember_pairs(ids: &[String], seen: &mut HashSet<(String, String)>) {
    for (index, left) in ids.iter().enumerate() {
        for right in &ids[index + 1..] {
            seen.insert((left.clone(), right.clone()));
        }
    }
}

fn ordered_pair(left: &str, right: &str) -> (String, String) {
    if left <= right {
        (left.to_string(), right.to_string())
    } else {
        (right.to_string(), left.to_string())
    }
}

/// Map one classified claim pair to a reviewable issue, or `None` when the
/// relation is merely informational.
///
/// A newer claim is never assumed correct: disjoint valid times only produce a
/// possible-supersession issue, and identical assertions at different times are
/// complementary rather than outdated.
fn claim_issue(
    candidate: &crate::knowledge_integrity::ClaimRelationCandidate,
) -> Option<QualityIssue> {
    let (kind, certainty, assessment, title) = match candidate.relation {
        KnowledgeRelationKind::Duplicate | KnowledgeRelationKind::NormalizedDuplicate => (
            QualityIssueKind::Duplicate,
            QualityCertainty::Definite,
            QualityAssessment::ExactDuplicate,
            "Claims say the same thing",
        ),
        KnowledgeRelationKind::NearDuplicate => (
            QualityIssueKind::NearDuplicate,
            QualityCertainty::Candidate,
            QualityAssessment::NearDuplicate,
            "Claims are similar",
        ),
        KnowledgeRelationKind::Contradicts => {
            if candidate.score >= 0.8 {
                (
                    QualityIssueKind::Contradiction,
                    QualityCertainty::Candidate,
                    QualityAssessment::ExplicitContradiction,
                    "Claims contradict each other",
                )
            } else {
                (
                    QualityIssueKind::Contradiction,
                    QualityCertainty::Candidate,
                    QualityAssessment::PossibleContradiction,
                    "Claims may contradict each other",
                )
            }
        }
        KnowledgeRelationKind::Supersedes => (
            QualityIssueKind::Outdated,
            QualityCertainty::Candidate,
            QualityAssessment::PossibleSupersession,
            "One claim may supersede another",
        ),
        KnowledgeRelationKind::TemporallyDistinct => {
            if candidate.object_compatible && candidate.polarity_compatible {
                // Same assertion at different times: complementary, not a
                // quality problem.
                return None;
            }
            (
                QualityIssueKind::Outdated,
                QualityCertainty::Candidate,
                QualityAssessment::PossibleSupersession,
                "Claims differ and are valid at different times",
            )
        }
        KnowledgeRelationKind::Uncertain => {
            if !candidate.object_compatible || !candidate.polarity_compatible {
                // Same subject and predicate but different assertion, with an
                // unknown boundary: a possible conflict, never a verdict.
                (
                    QualityIssueKind::Contradiction,
                    QualityCertainty::Candidate,
                    QualityAssessment::PossibleContradiction,
                    "Claims may contradict each other; validity is unknown",
                )
            } else {
                (
                    QualityIssueKind::Uncertain,
                    QualityCertainty::Candidate,
                    QualityAssessment::Uncertain,
                    "Claims cannot be compared confidently",
                )
            }
        }
        KnowledgeRelationKind::Related => return None,
    };

    let mut memory_ids = Vec::new();
    for memory in [&candidate.left.memory_id, &candidate.right.memory_id]
        .into_iter()
        .flatten()
    {
        if !memory_ids.contains(memory) {
            memory_ids.push(memory.clone());
        }
    }
    memory_ids.sort();
    let mut claim_ids = vec![candidate.left.id.clone(), candidate.right.id.clone()];
    claim_ids.sort();

    let mut evidence = candidate.reasons.clone();
    evidence.push(format!(
        "claim A: {} {} {} (valid {}..{})",
        candidate.left.subject_text,
        candidate.left.predicate,
        candidate.left.object_text,
        candidate.left.valid.from.as_deref().unwrap_or("?"),
        candidate.left.valid.to.as_deref().unwrap_or("?")
    ));
    evidence.push(format!(
        "claim B: {} {} {} (valid {}..{})",
        candidate.right.subject_text,
        candidate.right.predicate,
        candidate.right.object_text,
        candidate.right.valid.from.as_deref().unwrap_or("?"),
        candidate.right.valid.to.as_deref().unwrap_or("?")
    ));

    Some(QualityIssue {
        id: format!(
            "claim:{}:{}",
            candidate.relation.as_str(),
            claim_ids.join(",")
        ),
        kind,
        certainty,
        assessment,
        confidence: candidate.score,
        memory_ids,
        claim_ids,
        title: title.to_string(),
        explanation: format!(
            "{} vs {}: {} ({}). A newer record is not assumed correct; check \
             scope, time and context before acting.",
            candidate.left.subject_text,
            candidate.right.subject_text,
            candidate.relation.as_str(),
            assessment.as_str()
        ),
        evidence,
        decision: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_status_round_trips_and_rejects_unknown_values() {
        for status in [
            QualityDecisionStatus::Dismissed,
            QualityDecisionStatus::Resolved,
        ] {
            assert_eq!(
                QualityDecisionStatus::parse(status.as_str()).unwrap(),
                status
            );
        }
        assert!(QualityDecisionStatus::parse("maybe").is_err());
    }

    #[test]
    fn issue_ids_are_stable_and_order_independent() {
        assert_eq!(
            ordered_pair("mem_b", "mem_a"),
            ordered_pair("mem_a", "mem_b")
        );
        assert_eq!(
            ordered_pair("mem_a", "mem_b"),
            ("mem_a".into(), "mem_b".into())
        );
    }

    #[test]
    fn default_scan_is_bounded_and_user_facing() {
        let options = QualityScanOptions::default();
        assert!(options.limit <= MAX_QUALITY_ISSUES);
        assert!(options.include_claims);
        assert!(options.include_provenance);
        assert!(!options.include_decided);
    }
}

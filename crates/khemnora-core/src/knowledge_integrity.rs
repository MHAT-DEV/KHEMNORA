//! Knowledge integrity: duplicate, near-duplicate and contradiction candidate
//! generation plus temporal reasoning over claims.
//!
//! Every function here is read-only unless its name says `persist`. Persisted
//! candidates are advisory rows in `knowledge_relations`; nothing is merged,
//! archived or deleted. Candidate generation is bounded and uses inverted
//! indexes or subject/predicate grouping so a write never triggers a full
//! quadratic vault scan.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::knowledge::{
    canonical_scope, claim_from_row, evaluate_claim_confidence, fold_for_match, jaccard,
    normalize_unit, normalized_terms, round4, Claim, ClaimConfidence, ClaimConfidenceInputs,
    EvidenceReliability, KnowledgeRelationKind, KnowledgeSubjectKind, NewKnowledgeRelation,
    TemporalRelation, CLAIM_COLUMNS,
};
use crate::models::{validate_unit, DuplicateGroup, Memory, MemoryFilter};

/// Maximum memories inspected by one integrity pass.
pub const MAX_INTEGRITY_MEMORIES: usize = 5000;
/// Maximum claim rows inspected by one analysis.
pub const MAX_INTEGRITY_CLAIMS: usize = 5000;
/// Maximum near-duplicate pairs returned.
pub const MAX_NEAR_DUPLICATE_PAIRS: usize = 200;
/// Maximum candidate pairs tracked by the inverted index.
const MAX_TRACKED_PAIRS: usize = 200_000;
/// A term in more memories than this is treated as noise, not a candidate key.
const MAX_COMMON_POSTING: usize = 128;
/// Maximum claims compared inside one subject/predicate group.
const MAX_GROUP_MEMBERS: usize = 200;
/// Maximum claim pairs evaluated by one analysis.
const MAX_CLAIM_PAIRS: usize = 20_000;

/// One near-duplicate candidate with its evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearDuplicateCandidate {
    pub memory_a: Memory,
    pub memory_b: Memory,
    pub similarity: f64,
    pub shared_terms: Vec<String>,
    pub reasons: Vec<String>,
}

/// One classified pair of claims.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimRelationCandidate {
    pub left: Claim,
    pub right: Claim,
    pub relation: KnowledgeRelationKind,
    pub score: f64,
    pub reasons: Vec<String>,
    pub valid_relation: TemporalRelation,
    pub scope_compatible: bool,
    pub unit_compatible: bool,
    pub polarity_compatible: bool,
    pub object_compatible: bool,
}

/// Result of one bounded, resumable integrity pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntegrityScanReport {
    pub memories_scanned: usize,
    pub exact_groups: usize,
    pub normalized_groups: usize,
    pub near_pairs: usize,
    pub claim_pairs: usize,
    pub persisted: usize,
    /// Offset to pass to the next call, or `None` when the scan is complete.
    pub next_offset: Option<usize>,
    /// True when a cap stopped the scan before the whole requested range.
    pub bounded: bool,
}

// ------------------------------------------------------------- memory scans

fn scan_memories(store: &Store, limit: usize, offset: usize) -> Result<Vec<Memory>> {
    let limit = limit.clamp(1, MAX_INTEGRITY_MEMORIES);
    store.list_memories(&MemoryFilter {
        include_archived: false,
        limit,
        offset,
        ..MemoryFilter::default()
    })
}

fn groups_by_key(
    memories: &[Memory],
    key: impl Fn(&Memory) -> String,
    exclude_all_identical: bool,
    limit: usize,
) -> Vec<DuplicateGroup> {
    let mut groups: BTreeMap<String, Vec<Memory>> = BTreeMap::new();
    for memory in memories {
        let key = key(memory);
        if key.is_empty() {
            continue;
        }
        groups.entry(key).or_default().push(memory.clone());
    }
    let mut out: Vec<DuplicateGroup> = groups
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
        .filter(|(_, members)| {
            !exclude_all_identical
                || members
                    .iter()
                    .any(|member| member.content != members[0].content)
        })
        .map(|(normalized, memories)| DuplicateGroup {
            normalized,
            memories,
        })
        .collect();
    out.sort_by(|a, b| {
        b.memories
            .len()
            .cmp(&a.memories.len())
            .then_with(|| a.normalized.cmp(&b.normalized))
    });
    out.truncate(limit.max(1));
    out
}

/// Terms used for near-duplicate candidate generation.
///
/// Besides folded words, long non-ASCII runs contribute character bigrams.
/// That keeps unsegmented Thai, Chinese and Japanese text comparable without a
/// dictionary.
pub(crate) fn candidate_terms(text: &str) -> BTreeSet<String> {
    let mut terms = normalized_terms(text);
    let extras: Vec<String> = terms
        .iter()
        .filter(|term| term.chars().count() > 3 && !term.is_ascii())
        .flat_map(|term| {
            let chars: Vec<char> = term.chars().collect();
            chars
                .windows(2)
                .map(|window| format!("~{}", window.iter().collect::<String>()))
                .collect::<Vec<_>>()
        })
        .collect();
    terms.extend(extras);
    terms
}

fn length_ratio(a: &str, b: &str) -> f64 {
    let a = a.chars().count();
    let b = b.chars().count();
    let (min, max) = if a <= b { (a, b) } else { (b, a) };
    if max == 0 {
        0.0
    } else {
        min as f64 / max as f64
    }
}

/// Canonical memory text for normalized duplicate comparison.
///
/// Case, compatibility width, whitespace and punctuation are ignored; letters,
/// digits, combining marks and their order are preserved.
fn normalize_content(text: &str) -> String {
    let folded = fold_for_match(text);
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        if c.is_alphanumeric() || crate::knowledge::is_combining_mark(c) {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim().to_string()
}

impl Store {
    /// Groups of active memories whose content is byte-identical.
    pub fn find_exact_duplicate_groups(&self, limit: usize) -> Result<Vec<DuplicateGroup>> {
        let memories = scan_memories(self, MAX_INTEGRITY_MEMORIES, 0)?;
        Ok(groups_by_key(
            &memories,
            |memory| memory.content.clone(),
            false,
            limit,
        ))
    }

    /// Groups of active memories equal after Unicode-aware folding.
    ///
    /// Groups whose members are all byte-identical are excluded: those are
    /// already reported as exact duplicates.
    pub fn find_normalized_duplicate_groups(&self, limit: usize) -> Result<Vec<DuplicateGroup>> {
        let memories = scan_memories(self, MAX_INTEGRITY_MEMORIES, 0)?;
        Ok(groups_by_key(
            &memories,
            |memory| normalize_content(&memory.content),
            true,
            limit,
        ))
    }

    /// Near-duplicate candidates from an inverted term index.
    ///
    /// Each memory is only compared with memories sharing at least two indexed
    /// terms. Common terms are ignored, the tracked pair set is capped, and the
    /// scan is limited to [`MAX_INTEGRITY_MEMORIES`].
    pub fn find_near_duplicate_candidates(
        &self,
        threshold: f64,
        limit: usize,
    ) -> Result<Vec<NearDuplicateCandidate>> {
        validate_unit("near-duplicate threshold", threshold)?;
        let memories = scan_memories(self, MAX_INTEGRITY_MEMORIES, 0)?;
        if memories.len() < 2 {
            return Ok(Vec::new());
        }

        let features: Vec<BTreeSet<String>> = memories
            .iter()
            .map(|memory| candidate_terms(&memory.content))
            .collect();

        let mut postings: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (index, terms) in features.iter().enumerate() {
            for term in terms {
                postings.entry(term.as_str()).or_default().push(index);
            }
        }

        // A term shared by a large fraction of the vault says little about a
        // pair, so it is skipped instead of producing O(n^2) work.
        let common_cutoff = (memories.len() / 5).clamp(4, MAX_COMMON_POSTING);
        let mut shared_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for ids in postings.values() {
            if ids.len() < 2 || ids.len() > common_cutoff {
                continue;
            }
            for a in 0..ids.len() {
                for b in (a + 1)..ids.len() {
                    let pair = (ids[a], ids[b]);
                    if let Some(count) = shared_counts.get_mut(&pair) {
                        *count += 1;
                    } else if shared_counts.len() < MAX_TRACKED_PAIRS {
                        shared_counts.insert(pair, 1);
                    }
                }
            }
        }

        let mut candidates = Vec::new();
        for ((a, b), shared) in shared_counts {
            if shared < 2 {
                continue;
            }
            let similarity = jaccard(&features[a], &features[b]);
            let ratio = length_ratio(&memories[a].content, &memories[b].content);
            if similarity < threshold || ratio < 0.5 {
                continue;
            }
            let mut shared_terms: Vec<String> = features[a]
                .intersection(&features[b])
                .filter(|term| !term.starts_with('~'))
                .take(8)
                .cloned()
                .collect();
            if shared_terms.is_empty() {
                shared_terms = features[a]
                    .intersection(&features[b])
                    .take(8)
                    .cloned()
                    .collect();
            }
            candidates.push(NearDuplicateCandidate {
                memory_a: memories[a].clone(),
                memory_b: memories[b].clone(),
                similarity: round4(similarity),
                shared_terms,
                reasons: vec![
                    format!("{shared} shared indexed term(s)"),
                    format!("feature Jaccard {similarity:.3} >= {threshold:.3}"),
                    format!("content length ratio {ratio:.3} >= 0.500"),
                ],
            });
        }
        candidates.sort_by(|a, b| {
            b.similarity
                .total_cmp(&a.similarity)
                .then_with(|| a.memory_a.id.cmp(&b.memory_a.id))
                .then_with(|| a.memory_b.id.cmp(&b.memory_b.id))
        });
        candidates.truncate(limit.clamp(1, MAX_NEAR_DUPLICATE_PAIRS));
        Ok(candidates)
    }
}

// --------------------------------------------------------------- claim scans

/// Classify pairs inside subject/predicate groups.
///
/// `memory_filter` keeps only pairs that touch that memory, so a per-memory
/// request does not evaluate unrelated pairs. Bounds are the same as the full
/// analysis.
fn classify_claim_groups(
    groups: &BTreeMap<(String, String), Vec<Claim>>,
    memory_filter: Option<&str>,
    limit: usize,
) -> Vec<ClaimRelationCandidate> {
    let mut pairs = Vec::new();
    let mut evaluated = 0usize;
    'groups: for members in groups.values() {
        for i in 0..members.len().min(MAX_GROUP_MEMBERS) {
            for j in (i + 1)..members.len().min(MAX_GROUP_MEMBERS) {
                if let Some(memory) = memory_filter {
                    let touches = members[i].memory_id.as_deref() == Some(memory)
                        || members[j].memory_id.as_deref() == Some(memory);
                    if !touches {
                        continue;
                    }
                }
                if evaluated >= MAX_CLAIM_PAIRS {
                    break 'groups;
                }
                evaluated += 1;
                pairs.push(classify_claims(&members[i], &members[j]));
            }
        }
    }
    pairs.sort_by(|a, b| {
        claim_priority(a.relation)
            .cmp(&claim_priority(b.relation))
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.left.id.cmp(&b.left.id))
            .then_with(|| a.right.id.cmp(&b.right.id))
    });
    pairs.truncate(limit.clamp(1, MAX_INTEGRITY_CLAIMS));
    pairs
}

fn object_equal(left: &Claim, right: &Claim) -> bool {
    match (left.object_number, right.object_number) {
        (Some(a), Some(b)) => (a - b).abs() <= f64::EPSILON,
        _ => fold_for_match(&left.object_text) == fold_for_match(&right.object_text),
    }
}

fn unit_compatible(left: &Claim, right: &Claim) -> bool {
    match (&left.object_unit, &right.object_unit) {
        (None, None) => true,
        (Some(a), Some(b)) => normalize_unit(a) == normalize_unit(b),
        _ => false,
    }
}

fn scope_compatible(left: &Claim, right: &Claim) -> bool {
    canonical_scope(&left.scope) == canonical_scope(&right.scope)
}

fn classify_claims(left: &Claim, right: &Claim) -> ClaimRelationCandidate {
    let valid_relation = left
        .valid
        .relation_to(&right.valid)
        .unwrap_or(TemporalRelation::Uncertain);
    let unit_ok = unit_compatible(left, right);
    let scope_ok = scope_compatible(left, right);
    let polarity_ok = left.polarity == right.polarity;
    let same_object = object_equal(left, right);
    let mut reasons = vec![
        format!("same subject key `{}`", left.subject_text),
        format!("same predicate `{}`", left.predicate),
        format!("valid-time relation {}", valid_relation.as_str()),
    ];
    if !unit_ok {
        reasons.push(format!(
            "unit mismatch: {:?} vs {:?}",
            left.object_unit, right.object_unit
        ));
    }
    if !scope_ok {
        reasons.push(format!(
            "scope mismatch: {} vs {}",
            canonical_scope(&left.scope),
            canonical_scope(&right.scope)
        ));
    }
    if !polarity_ok {
        reasons.push("opposite polarity".to_string());
    }
    if !same_object {
        reasons.push(format!(
            "different object: `{}` vs `{}`",
            left.object_text, right.object_text
        ));
    }

    let (relation, mut score) = if left.content_key == right.content_key {
        reasons.push("identical content key: same information".to_string());
        (KnowledgeRelationKind::Duplicate, 0.95)
    } else if left.superseded_by.as_deref() == Some(right.id.as_str())
        || right.superseded_by.as_deref() == Some(left.id.as_str())
    {
        reasons.push("explicit supported supersession".to_string());
        (KnowledgeRelationKind::Supersedes, 1.0)
    } else if !unit_ok {
        reasons.push("different or missing units: not a contradiction".to_string());
        (KnowledgeRelationKind::Uncertain, 0.2)
    } else if !scope_ok {
        reasons.push("different or missing scope: not a contradiction".to_string());
        (KnowledgeRelationKind::Uncertain, 0.2)
    } else {
        match valid_relation {
            TemporalRelation::Before | TemporalRelation::After => {
                reasons.push("valid intervals are disjoint: temporally different".to_string());
                (KnowledgeRelationKind::TemporallyDistinct, 0.8)
            }
            TemporalRelation::Overlaps
            | TemporalRelation::Contains
            | TemporalRelation::ContainedBy
            | TemporalRelation::Equal => {
                if !same_object || !polarity_ok {
                    reasons.push(
                        "overlapping valid time with incompatible assertion: contradiction"
                            .to_string(),
                    );
                    let mut score: f64 = 0.6;
                    if !left.valid.is_fully_unknown() && !right.valid.is_fully_unknown() {
                        score += 0.15;
                    }
                    if left.object_unit.is_some() && right.object_unit.is_some() {
                        score += 0.1;
                    }
                    if !left.scope.as_object().is_none_or(|scope| scope.is_empty()) {
                        score += 0.1;
                    }
                    (KnowledgeRelationKind::Contradicts, score.min(0.95))
                } else {
                    reasons.push("overlapping valid time with equivalent assertion".to_string());
                    (KnowledgeRelationKind::Related, 0.5)
                }
            }
            TemporalRelation::Uncertain => {
                reasons.push("time boundary unknown: cannot decide".to_string());
                (KnowledgeRelationKind::Uncertain, 0.3)
            }
        }
    };
    score = round4(score.clamp(0.0, 1.0));
    ClaimRelationCandidate {
        left: left.clone(),
        right: right.clone(),
        relation,
        score,
        reasons,
        valid_relation,
        scope_compatible: scope_ok,
        unit_compatible: unit_ok,
        polarity_compatible: polarity_ok,
        object_compatible: same_object,
    }
}

fn claim_priority(relation: KnowledgeRelationKind) -> u8 {
    match relation {
        KnowledgeRelationKind::Supersedes => 0,
        KnowledgeRelationKind::Duplicate => 1,
        KnowledgeRelationKind::Contradicts => 2,
        KnowledgeRelationKind::TemporallyDistinct => 3,
        KnowledgeRelationKind::NearDuplicate => 4,
        KnowledgeRelationKind::Related => 5,
        KnowledgeRelationKind::Uncertain => 6,
        KnowledgeRelationKind::NormalizedDuplicate => 7,
    }
}

impl Store {
    /// Classify claim pairs grouped by subject and predicate.
    ///
    /// Pairs are bounded per group and overall. Unknown units, scopes or time
    /// boundaries produce `uncertain`, never `contradicts`.
    pub fn analyze_claim_relations(&self, limit: usize) -> Result<Vec<ClaimRelationCandidate>> {
        self.analyze_claim_relations_for(None, limit)
    }

    fn analyze_claim_relations_for(
        &self,
        subject_key: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ClaimRelationCandidate>> {
        let claims = self.list_claims(None, MAX_INTEGRITY_CLAIMS)?;
        let mut groups: BTreeMap<(String, String), Vec<Claim>> = BTreeMap::new();
        for claim in claims {
            let key = crate::knowledge::normalize_entity_name(&claim.subject_text);
            if let Some(filter) = subject_key {
                if crate::knowledge::normalize_entity_name(filter) != key {
                    continue;
                }
            }
            groups
                .entry((key, claim.predicate.clone()))
                .or_default()
                .push(claim);
        }
        Ok(classify_claim_groups(&groups, None, limit))
    }

    /// Classify claim pairs that involve one memory.
    ///
    /// It reads the same bounded claim set as the full analysis but only
    /// evaluates groups the memory has a claim in, and only pairs where one
    /// side belongs to that memory. This keeps an explicit related-knowledge
    /// request from doing the whole-vault pair work.
    pub fn analyze_claim_relations_for_memory(
        &self,
        memory_id: &str,
        limit: usize,
    ) -> Result<Vec<ClaimRelationCandidate>> {
        let claims = self.list_claims(None, MAX_INTEGRITY_CLAIMS)?;
        let target_keys: BTreeSet<(String, String)> = claims
            .iter()
            .filter(|claim| claim.memory_id.as_deref() == Some(memory_id))
            .map(|claim| {
                (
                    crate::knowledge::normalize_entity_name(&claim.subject_text),
                    claim.predicate.clone(),
                )
            })
            .collect();
        if target_keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut groups: BTreeMap<(String, String), Vec<Claim>> = BTreeMap::new();
        for claim in claims {
            let key = (
                crate::knowledge::normalize_entity_name(&claim.subject_text),
                claim.predicate.clone(),
            );
            if target_keys.contains(&key) {
                groups.entry(key).or_default().push(claim);
            }
        }
        Ok(classify_claim_groups(&groups, Some(memory_id), limit))
    }

    /// Explain how two specific claims relate: duplicate, explicit
    /// supersession, contradiction, temporal difference or uncertainty.
    ///
    /// It uses the same classifier as the bounded scans, so an explicit pair
    /// explanation cannot disagree with the integrity report. It is read-only.
    pub fn explain_claim_pair(
        &self,
        left_id: &str,
        right_id: &str,
    ) -> Result<ClaimRelationCandidate> {
        if left_id == right_id {
            return Err(KhemnoraError::Invalid(
                "a claim cannot be compared with itself".to_string(),
            ));
        }
        let left = self
            .get_claim(left_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {left_id}")))?;
        let right = self
            .get_claim(right_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {right_id}")))?;
        Ok(classify_claims(&left, &right))
    }

    /// Claim pairs classified as contradictions, temporal differences or
    /// uncertainty. Optionally restricted to one subject text.
    pub fn temporal_conflicts(
        &self,
        subject: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ClaimRelationCandidate>> {
        let pairs = self.analyze_claim_relations_for(subject, MAX_INTEGRITY_CLAIMS)?;
        Ok(pairs
            .into_iter()
            .filter(|pair| {
                matches!(
                    pair.relation,
                    KnowledgeRelationKind::Contradicts
                        | KnowledgeRelationKind::TemporallyDistinct
                        | KnowledgeRelationKind::Uncertain
                )
            })
            .take(limit.clamp(1, MAX_INTEGRITY_CLAIMS))
            .collect())
    }

    /// Claims valid and believed at `at`.
    ///
    /// Both timelines must contain the instant. The SQL prefilter uses the
    /// temporal indexes, so matches are not lost behind a row cap; rows with a
    /// fully unknown boundary are then excluded rather than guessed.
    pub fn claims_at(&self, at: &str, subject: Option<&str>, limit: usize) -> Result<Vec<Claim>> {
        crate::knowledge::parse_instant(at)?;
        let subject_key = subject.map(crate::knowledge::normalize_entity_name);
        let sql = format!(
            "SELECT {CLAIM_COLUMNS} FROM claims \
             WHERE (:subject IS NULL OR subject_key = :subject) \
               AND tx_from <= :at AND (tx_to IS NULL OR tx_to > :at) \
               AND (valid_from IS NULL OR valid_from <= :at) \
               AND (valid_to IS NULL OR valid_to > :at) \
             ORDER BY tx_from, id LIMIT :limit"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::named_params! {
                ":subject": subject_key,
                ":at": at,
                ":limit": limit.clamp(1, crate::knowledge::MAX_CLAIM_SCAN) as i64,
            },
            claim_from_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            let claim = row?;
            if claim.state_at(at)? == Some(true) {
                out.push(claim);
            }
        }
        Ok(out)
    }

    /// Explain a claim's confidence from stored evidence and reviewed
    /// relations. Missing evidence stays visible in `unknowns`.
    pub fn explain_claim_confidence(&self, claim_id: &str) -> Result<ClaimConfidence> {
        let claim = self
            .get_claim(claim_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {claim_id}")))?;
        let evidence = self.claim_evidence(claim_id)?;
        let reliabilities = evidence
            .iter()
            .map(|row| EvidenceReliability {
                reliability: row.source_reliability,
                basis: row.reliability_basis.clone(),
            })
            .collect();
        let base_confidence = match &claim.memory_id {
            Some(memory_id) => self.get_memory(memory_id)?.map(|memory| memory.confidence),
            None => claim.confidence,
        };
        let (corroborating, contradicting) = self.claim_relation_counts(claim_id)?;
        Ok(evaluate_claim_confidence(&ClaimConfidenceInputs {
            base_confidence,
            reliabilities,
            corroborating_sources: corroborating,
            contradicting_sources: contradicting,
            independently_verified: false,
        }))
    }

    fn claim_relation_counts(&self, claim_id: &str) -> Result<(u32, u32)> {
        let mut stmt = self.conn.prepare(
            "SELECT relation, COUNT(*) FROM knowledge_relations \
             WHERE status = 'confirmed' AND ((left_kind = 'claim' AND left_id = ?1) \
                 OR (right_kind = 'claim' AND right_id = ?1)) \
             GROUP BY relation",
        )?;
        let rows = stmt.query_map([claim_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut corroborating = 0u32;
        let mut contradicting = 0u32;
        for row in rows {
            let (relation, count) = row?;
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            match relation.as_str() {
                "duplicate" | "normalized_duplicate" => corroborating += count,
                "contradicts" => contradicting += count,
                _ => {}
            }
        }
        Ok((corroborating, contradicting))
    }

    /// Persist duplicate, near-duplicate and claim-relation candidates for one
    /// bounded page of memories.
    ///
    /// Nothing is merged or deleted. Re-running the same page is idempotent:
    /// existing candidates update, confirmed or rejected rows are untouched.
    pub fn persist_integrity_candidates(
        &mut self,
        near_threshold: f64,
        limit: usize,
        offset: usize,
    ) -> Result<IntegrityScanReport> {
        validate_unit("near-duplicate threshold", near_threshold)?;
        let limit = limit.clamp(1, MAX_INTEGRITY_MEMORIES);
        // Fetch one extra row to know whether another page exists.
        let page = scan_memories(self, limit + 1, offset)?;
        let has_more = page.len() > limit;
        let memories: Vec<Memory> = page.into_iter().take(limit).collect();

        let exact_groups = groups_by_key(&memories, |memory| memory.content.clone(), false, 100);
        let normalized_groups = groups_by_key(
            &memories,
            |memory| normalize_content(&memory.content),
            true,
            100,
        );
        let near = self.find_near_duplicate_candidates(near_threshold, 100)?;
        // Keep near pairs inside the scanned page so persistence follows the
        // page cursor.
        let page_ids: BTreeSet<&str> = memories.iter().map(|memory| memory.id.as_str()).collect();
        let near: Vec<NearDuplicateCandidate> = near
            .into_iter()
            .filter(|pair| {
                page_ids.contains(pair.memory_a.id.as_str())
                    && page_ids.contains(pair.memory_b.id.as_str())
            })
            .collect();
        let claim_pairs = self.analyze_claim_relations(limit)?;

        let mut persisted = 0usize;
        for group in &exact_groups {
            for pair in group.memories.windows(2) {
                self.record_knowledge_relation(&NewKnowledgeRelation::new(
                    KnowledgeSubjectKind::Memory,
                    &pair[0].id,
                    KnowledgeSubjectKind::Memory,
                    &pair[1].id,
                    KnowledgeRelationKind::Duplicate,
                    1.0,
                ))?;
                persisted += 1;
            }
        }
        for group in &normalized_groups {
            for pair in group.memories.windows(2) {
                self.record_knowledge_relation(&NewKnowledgeRelation::new(
                    KnowledgeSubjectKind::Memory,
                    &pair[0].id,
                    KnowledgeSubjectKind::Memory,
                    &pair[1].id,
                    KnowledgeRelationKind::NormalizedDuplicate,
                    0.98,
                ))?;
                persisted += 1;
            }
        }
        for pair in &near {
            self.record_knowledge_relation(
                &NewKnowledgeRelation::new(
                    KnowledgeSubjectKind::Memory,
                    &pair.memory_a.id,
                    KnowledgeSubjectKind::Memory,
                    &pair.memory_b.id,
                    KnowledgeRelationKind::NearDuplicate,
                    pair.similarity,
                )
                .with_reasons(pair.reasons.clone()),
            )?;
            persisted += 1;
        }
        for pair in &claim_pairs {
            self.record_knowledge_relation(
                &NewKnowledgeRelation::new(
                    KnowledgeSubjectKind::Claim,
                    &pair.left.id,
                    KnowledgeSubjectKind::Claim,
                    &pair.right.id,
                    pair.relation,
                    pair.score,
                )
                .with_reasons(pair.reasons.clone()),
            )?;
            persisted += 1;
        }

        Ok(IntegrityScanReport {
            memories_scanned: memories.len(),
            exact_groups: exact_groups.len(),
            normalized_groups: normalized_groups.len(),
            near_pairs: near.len(),
            claim_pairs: claim_pairs.len(),
            persisted,
            next_offset: has_more.then_some(offset + memories.len()),
            bounded: has_more || memories.len() >= MAX_INTEGRITY_MEMORIES,
        })
    }
}

/// Summary counts for one claim pair, useful in reports.
pub fn claim_relation_summary(pairs: &[ClaimRelationCandidate]) -> BTreeMap<String, usize> {
    let mut summary = BTreeMap::new();
    for pair in pairs {
        *summary
            .entry(pair.relation.as_str().to_string())
            .or_insert(0) += 1;
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::TimeInterval;

    #[test]
    fn unit_compatibility_requires_both_sides() {
        let mut a = Claim {
            id: "a".into(),
            memory_id: None,
            subject_entity_id: None,
            subject_text: "Acme".into(),
            predicate: "employees".into(),
            object_text: "120".into(),
            object_entity_id: None,
            object_number: Some(120.0),
            object_unit: Some("people".into()),
            polarity: 1,
            scope: serde_json::json!({}),
            valid: TimeInterval::unbounded(),
            tx_from: "2025-01-01T00:00:00Z".into(),
            tx_to: None,
            confidence: None,
            confidence_basis: serde_json::json!({}),
            status: crate::knowledge::ClaimStatus::Asserted,
            superseded_by: None,
            content_key: "k".into(),
            created_at: "2025-01-01T00:00:00Z".into(),
            updated_at: "2025-01-01T00:00:00Z".into(),
            metadata: serde_json::json!({}),
        };
        let mut b = a.clone();
        assert!(unit_compatible(&a, &b));
        b.object_unit = Some("percent".into());
        assert!(!unit_compatible(&a, &b));
        b.object_unit = None;
        assert!(!unit_compatible(&a, &b));
        a.object_unit = None;
        b.object_unit = None;
        assert!(unit_compatible(&a, &b));
    }

    #[test]
    fn candidate_terms_add_bigrams_for_unsegmented_text() {
        let terms = candidate_terms("กรุงเทพ");
        assert!(terms.contains("กรุงเทพ"));
        assert!(terms.iter().any(|term| term.starts_with('~')));
        let english = candidate_terms("Bangkok capital");
        assert!(english.contains("bangkok"));
        assert!(!english.iter().any(|term| term.starts_with('~')));
    }
}

//! Memory intelligence: temporal validity, calibrated confidence, utility and
//! freshness scoring, non-destructive decay advice, near-duplicate detection,
//! provenance-complete synthesis and explainable lifecycle transitions.
//!
//! Nothing in this module deletes a memory. Decay produces advisory
//! recommendations; applying them archives (a reversible state) only the
//! explicitly listed ids. Every mutation preserves the previous revision.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::db::{audit, insert_revision, read_memory, Store};
use crate::error::{KhemnoraError, Result};
use crate::models::{
    link_type, validate_unit, Memory, MemoryFilter, MemoryLink, MemorySource, VerificationStatus,
};
use crate::now_rfc3339;

/// Upper bound on memories analyzed by one duplicate/synthesis scan.
const MAX_ANALYZED_MEMORIES: usize = 500;
/// Upper bound on returned near-duplicate pairs.
const MAX_DUPLICATE_PAIRS: usize = 100;
/// Upper bound on revision summaries returned by [`Store::explain_memory`].
const MAX_EXPLAINED_REVISIONS: usize = 20;

// ------------------------------------------------------------------ temporal

/// Where a memory sits in time at a given instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemporalState {
    /// Archived, whatever its validity window says.
    Archived,
    /// `valid_from` lies in the future.
    Future,
    /// Inside the validity window (or no window).
    Active,
    /// `valid_to` has passed.
    Expired,
}

impl TemporalState {
    pub fn as_str(&self) -> &'static str {
        match self {
            TemporalState::Archived => "archived",
            TemporalState::Future => "future",
            TemporalState::Active => "active",
            TemporalState::Expired => "expired",
        }
    }
}

fn instant(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.trim())
        .ok()
        .map(|parsed| parsed.with_timezone(&Utc))
}

/// Temporal state of `memory` at `at` (RFC 3339).
///
/// An unparseable reference instant is treated as "now" semantics: the memory is
/// reported active rather than silently hidden. Unparseable validity bounds are
/// ignored, which keeps malformed legacy data visible instead of deleting it.
pub fn temporal_state(memory: &Memory, at: &str) -> TemporalState {
    if memory.archived_at.is_some() {
        return TemporalState::Archived;
    }
    let Some(at) = instant(at) else {
        return TemporalState::Active;
    };
    if let Some(from) = memory.valid_from.as_deref().and_then(instant) {
        if at < from {
            return TemporalState::Future;
        }
    }
    if let Some(to) = memory.valid_to.as_deref().and_then(instant) {
        if at >= to {
            return TemporalState::Expired;
        }
    }
    TemporalState::Active
}

// --------------------------------------------------------------- confidence

/// Evidence quality inputs for confidence calibration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EvidenceQuality {
    /// Reliability of the originating source, `0.0..=1.0`.
    pub source_reliability: f64,
    /// Independent sources that agree.
    pub corroborations: u32,
    /// Independent sources that disagree.
    pub contradictions: u32,
    /// Whether the claim was checked independently of its source.
    pub independently_verified: bool,
}

impl Default for EvidenceQuality {
    fn default() -> Self {
        Self {
            source_reliability: 0.5,
            corroborations: 0,
            contradictions: 0,
            independently_verified: false,
        }
    }
}

/// Calibrate a stored confidence against evidence quality.
///
/// Corroboration has diminishing returns, contradictions subtract, and the
/// result is capped below certainty unless independent verification exists. The
/// function never returns more than `0.98`: KHEMNORA does not claim certainty.
pub fn calibrate_confidence(prior: f64, evidence: &EvidenceQuality) -> f64 {
    let prior = prior.clamp(0.0, 1.0);
    let reliability = evidence.source_reliability.clamp(0.0, 1.0);
    let mut confidence = prior * 0.6 + reliability * 0.4;
    let corroboration = 1.0 - (-(f64::from(evidence.corroborations)) / 2.0).exp();
    confidence += 0.15 * corroboration;
    confidence -= 0.2 * f64::from(evidence.contradictions.min(2));
    if evidence.independently_verified {
        confidence = confidence.max(0.6);
    }
    if evidence.corroborations == 0 {
        confidence = confidence.min(0.9);
    }
    confidence.clamp(0.0, 0.98)
}

/// Reliability attributed to a verification status.
pub fn verification_reliability(status: VerificationStatus) -> f64 {
    match status {
        VerificationStatus::Verified => 0.95,
        VerificationStatus::UserProvided => 0.9,
        VerificationStatus::Inference => 0.6,
        VerificationStatus::AiGenerated => 0.55,
        VerificationStatus::Unverified => 0.5,
        VerificationStatus::Conflicting => 0.3,
        VerificationStatus::Outdated => 0.2,
    }
}

// ------------------------------------------------------------------ scoring

/// Inputs for memory scoring. `now` is explicit so results are reproducible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoringPolicy {
    pub now: String,
    /// Days after which freshness halves.
    pub half_life_days: f64,
    /// Optional reference text (the current task) for relevance.
    pub reference: Option<String>,
}

impl Default for ScoringPolicy {
    fn default() -> Self {
        Self {
            now: now_rfc3339(),
            half_life_days: 90.0,
            reference: None,
        }
    }
}

impl ScoringPolicy {
    pub fn at(now: impl Into<String>) -> Self {
        Self {
            now: now.into(),
            ..Self::default()
        }
    }

    pub fn with_reference(mut self, reference: impl Into<String>) -> Self {
        self.reference = Some(reference.into());
        self
    }
}

/// Explainable score for one memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryScore {
    /// Overlap with the scoring reference (`0.5` when no reference is given).
    pub relevance: f64,
    pub importance: f64,
    /// Exponential freshness in `0.0..=1.0`.
    pub freshness: f64,
    /// Calibrated confidence in `0.0..=0.98`.
    pub confidence: f64,
    /// Weighted combination used for ranking and decay advice.
    pub utility: f64,
    pub age_days: f64,
    pub reasons: Vec<String>,
}

fn text_features(text: &str) -> BTreeSet<String> {
    let mut features = BTreeSet::new();
    for token in text
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|token| !token.is_empty())
    {
        features.insert(token.to_string());
        let chars: Vec<char> = token.chars().collect();
        if chars.len() >= 3 {
            for window in chars.windows(3) {
                features.insert(window.iter().collect());
            }
        }
    }
    features
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    intersection / union
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

/// Score one memory for utility, freshness and calibrated confidence.
pub fn score_memory(memory: &Memory, policy: &ScoringPolicy) -> MemoryScore {
    let now = instant(&policy.now).unwrap_or_else(Utc::now);
    let updated = instant(&memory.updated_at);
    let age_days = updated
        .map(|updated| (now - updated).num_seconds().max(0) as f64 / 86_400.0)
        .unwrap_or(0.0);

    let half_life = policy.half_life_days.max(0.0);
    let freshness = if half_life <= f64::EPSILON {
        0.0
    } else {
        0.5f64.powf(age_days / half_life)
    };

    let relevance = match policy.reference.as_deref() {
        Some(reference) => jaccard(
            &text_features(&format!(
                "{} {}",
                memory.content,
                memory.abstraction.as_deref().unwrap_or("")
            )),
            &text_features(reference),
        ),
        None => 0.5,
    };

    let evidence = EvidenceQuality {
        source_reliability: verification_reliability(memory.verification),
        corroborations: u32::from(memory.verification == VerificationStatus::Verified),
        contradictions: u32::from(memory.verification == VerificationStatus::Conflicting),
        independently_verified: memory.verification == VerificationStatus::Verified,
    };
    let confidence = calibrate_confidence(memory.confidence, &evidence);

    let utility = 0.35 * relevance
        + 0.25 * memory.importance.clamp(0.0, 1.0)
        + 0.20 * freshness
        + 0.20 * confidence;

    let reasons = vec![
        format!("freshness {freshness:.3} (age {age_days:.1} d, half-life {half_life:.0} d)"),
        match policy.reference {
            Some(_) => format!("relevance {relevance:.3} (feature overlap with reference)"),
            None => "relevance 0.500 (no reference text supplied)".to_string(),
        },
        format!(
            "confidence {confidence:.3} (calibrated from {:.2} prior, verification {})",
            memory.confidence, memory.verification
        ),
        format!("importance {:.3}, utility {utility:.3}", memory.importance),
    ];

    MemoryScore {
        relevance: round4(relevance),
        importance: round4(memory.importance),
        freshness: round4(freshness),
        confidence: round4(confidence),
        utility: round4(utility),
        age_days: round4(age_days),
        reasons,
    }
}

// -------------------------------------------------------------------- decay

/// Advisory decay policy. Thresholds only classify; nothing is deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecayPolicy {
    pub scoring: ScoringPolicy,
    /// Below this utility a memory is worth reviewing.
    pub review_below: f64,
    /// Below this utility (and past `min_age_days`) it is an archive candidate.
    pub archive_below: f64,
    /// Never recommend archiving a memory younger than this.
    pub min_age_days: f64,
    /// Maximum memories analyzed.
    pub limit: usize,
}

impl Default for DecayPolicy {
    fn default() -> Self {
        Self {
            scoring: ScoringPolicy::default(),
            review_below: 0.35,
            archive_below: 0.15,
            min_age_days: 7.0,
            limit: 200,
        }
    }
}

/// What decay suggests for one memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecayAction {
    Keep,
    Review,
    ArchiveCandidate,
}

/// One advisory decay recommendation. Applying it is always explicit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecayRecommendation {
    pub memory_id: String,
    pub action: DecayAction,
    pub score: MemoryScore,
    pub reasons: Vec<String>,
}

impl Store {
    /// Rank active memories by utility and classify them for review/archival.
    ///
    /// This is read-only. It never archives or deletes anything.
    pub fn decay_recommendations(&self, policy: &DecayPolicy) -> Result<Vec<DecayRecommendation>> {
        for (name, value) in [
            ("review_below", policy.review_below),
            ("archive_below", policy.archive_below),
        ] {
            validate_unit(name, value)?;
        }
        if policy.archive_below > policy.review_below {
            return Err(KhemnoraError::Invalid(
                "archive_below must not exceed review_below".to_string(),
            ));
        }
        let memories = self.list_memories(&MemoryFilter {
            include_archived: false,
            limit: policy.limit.clamp(1, 100_000),
            ..MemoryFilter::default()
        })?;
        let mut out = Vec::new();
        for memory in memories {
            let score = score_memory(&memory, &policy.scoring);
            let mut reasons = Vec::new();
            let action = if memory.archived_at.is_some() {
                DecayAction::Keep
            } else if score.utility < policy.archive_below && score.age_days >= policy.min_age_days
            {
                reasons.push(format!(
                    "utility {:.3} below archive threshold {:.3} and age {:.1} d >= {:.1} d",
                    score.utility, policy.archive_below, score.age_days, policy.min_age_days
                ));
                DecayAction::ArchiveCandidate
            } else if score.utility < policy.review_below {
                reasons.push(format!(
                    "utility {:.3} below review threshold {:.3}",
                    score.utility, policy.review_below
                ));
                DecayAction::Review
            } else {
                reasons.push(format!(
                    "utility {:.3} at or above review threshold {:.3}",
                    score.utility, policy.review_below
                ));
                DecayAction::Keep
            };
            if memory.verification == VerificationStatus::Conflicting {
                reasons.push("verification is conflicting: resolve before decay".to_string());
            }
            if !memory.tags.is_empty() {
                reasons.push(format!("tags: {}", memory.tags.join(", ")));
            }
            out.push(DecayRecommendation {
                memory_id: memory.id,
                action,
                score,
                reasons,
            });
        }
        out.sort_by(|a, b| {
            a.score
                .utility
                .total_cmp(&b.score.utility)
                .then_with(|| a.memory_id.cmp(&b.memory_id))
        });
        Ok(out)
    }

    /// Archive explicitly listed memories as a decay action.
    ///
    /// Archival is reversible and keeps every revision. Empty input is an error:
    /// callers must pass ids they reviewed, never a wildcard.
    pub fn apply_decay(
        &mut self,
        memory_ids: &[String],
        note: &str,
        actor: &str,
    ) -> Result<Vec<Memory>> {
        if memory_ids.is_empty() {
            return Err(KhemnoraError::Invalid(
                "apply_decay requires explicit memory ids".to_string(),
            ));
        }
        let mut archived = Vec::new();
        for id in memory_ids {
            let memory = self
                .get_memory(id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
            if memory.archived_at.is_some() {
                continue;
            }
            archived.push(self.update_memory(
                id,
                &crate::models::MemoryPatch {
                    archive: true,
                    change_note: Some(note.to_string()),
                    ..Default::default()
                },
                actor,
            )?);
        }
        Ok(archived)
    }
}

// ------------------------------------------------------------- duplicates

/// Two memories whose feature sets overlap above a threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearDuplicatePair {
    pub memory_a: Memory,
    pub memory_b: Memory,
    pub similarity: f64,
    pub shared_terms: Vec<String>,
}

impl Store {
    /// Advisory near-duplicate detection over active memories.
    ///
    /// Exact normalized duplicates are reported by
    /// [`Store::find_duplicate_memories`]; this adds partial overlap. Analysis is
    /// bounded to the most recently updated memories and never merges anything.
    pub fn find_near_duplicates(&self, threshold: f64) -> Result<Vec<NearDuplicatePair>> {
        validate_unit("threshold", threshold)?;
        let memories = self.list_memories(&MemoryFilter {
            include_archived: false,
            limit: MAX_ANALYZED_MEMORIES,
            ..MemoryFilter::default()
        })?;
        let features: Vec<BTreeSet<String>> = memories
            .iter()
            .map(|memory| text_features(&memory.content))
            .collect();
        let mut pairs = Vec::new();
        for i in 0..memories.len() {
            for j in (i + 1)..memories.len() {
                let similarity = jaccard(&features[i], &features[j]);
                if similarity < threshold {
                    continue;
                }
                let shared_terms = features[i]
                    .intersection(&features[j])
                    .filter(|term| term.chars().count() > 3)
                    .take(8)
                    .cloned()
                    .collect();
                pairs.push(NearDuplicatePair {
                    memory_a: memories[i].clone(),
                    memory_b: memories[j].clone(),
                    similarity: round4(similarity),
                    shared_terms,
                });
            }
        }
        pairs.sort_by(|a, b| {
            b.similarity
                .total_cmp(&a.similarity)
                .then_with(|| a.memory_a.id.cmp(&b.memory_a.id))
                .then_with(|| a.memory_b.id.cmp(&b.memory_b.id))
        });
        pairs.truncate(MAX_DUPLICATE_PAIRS);
        Ok(pairs)
    }
}

// -------------------------------------------------------------- synthesis

/// How the stored evidence supports one synthesized claim.
///
/// This is a provenance classification, not fact verification: it says what
/// KHEMNORA has on record, never that the claim is true.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimSupport {
    /// One attached source reference supports this record.
    Direct,
    /// Two or more distinct attached source references.
    MultipleSources,
    /// The record was produced by inference, with no attached source.
    Inferred,
    /// An explicit contradiction link connects it to another member.
    Conflicting,
    /// No attached source and no model-derived origin to explain.
    Insufficient,
    /// Model-generated with no attached source.
    Unsupported,
}

impl ClaimSupport {
    pub fn as_str(self) -> &'static str {
        match self {
            ClaimSupport::Direct => "direct",
            ClaimSupport::MultipleSources => "multiple_sources",
            ClaimSupport::Inferred => "inferred",
            ClaimSupport::Conflicting => "conflicting",
            ClaimSupport::Insufficient => "insufficient",
            ClaimSupport::Unsupported => "unsupported",
        }
    }
}

/// One sourced claim in a synthesis. `content` is copied verbatim from the
/// memory; synthesis never invents or paraphrases a fact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SynthesisClaim {
    pub memory_id: String,
    pub content: String,
    pub verification: VerificationStatus,
    pub confidence: f64,
    /// Distinct attached evidence references (document/locator/quote).
    #[serde(default)]
    pub source_count: usize,
    /// Stored quotes or locators, bounded, in source order.
    #[serde(default)]
    pub source_excerpts: Vec<String>,
    /// Provenance classification; never a truth verdict.
    #[serde(default = "default_claim_support")]
    pub support: ClaimSupport,
}

fn default_claim_support() -> ClaimSupport {
    ClaimSupport::Insufficient
}

/// Provenance-complete digest of several memories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySynthesis {
    pub memory_ids: Vec<String>,
    pub claims: Vec<SynthesisClaim>,
    /// Terms present in every member.
    pub shared_terms: Vec<String>,
    /// Explicit contradiction links between members, as id pairs.
    pub conflicts: Vec<(String, String)>,
    pub document_ids: Vec<String>,
    /// Member ids with no attached source document or quote.
    pub missing_provenance: Vec<String>,
}

impl MemorySynthesis {
    /// Count of claims per support classification, for a compact report.
    pub fn support_counts(&self) -> std::collections::BTreeMap<String, usize> {
        let mut counts = std::collections::BTreeMap::new();
        for claim in &self.claims {
            *counts
                .entry(claim.support.as_str().to_string())
                .or_insert(0) += 1;
        }
        counts
    }
}

impl Store {
    /// Build a structured, provenance-complete synthesis of `memory_ids`.
    ///
    /// Every claim keeps its memory id and verbatim content. Conflicts are
    /// reported, never resolved by choosing a winner. A missing id fails the
    /// whole request instead of silently dropping it.
    pub fn synthesize_memories(&self, memory_ids: &[String]) -> Result<MemorySynthesis> {
        let mut ids: Vec<String> = Vec::new();
        for id in memory_ids {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        if ids.is_empty() {
            return Err(KhemnoraError::Invalid(
                "synthesis requires at least one memory id".to_string(),
            ));
        }

        let mut claims = Vec::new();
        let mut features: Vec<BTreeSet<String>> = Vec::new();
        let mut document_ids = BTreeSet::new();
        let mut missing_provenance = Vec::new();
        for id in &ids {
            let memory = self
                .get_memory(id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
            features.push(text_features(&memory.content));
            let sources: Vec<MemorySource> = self.memory_sources(id)?;
            let mut distinct_refs: BTreeSet<String> = BTreeSet::new();
            let mut excerpts: Vec<String> = Vec::new();
            for source in &sources {
                if let Some(document_id) = &source.document_id {
                    document_ids.insert(document_id.clone());
                }
                distinct_refs.insert(format!(
                    "{:?}|{:?}|{:?}",
                    source.document_id, source.locator, source.quote
                ));
                if excerpts.len() < 3 {
                    if let Some(quote) = &source.quote {
                        excerpts.push(quote.clone());
                    } else if let Some(locator) = &source.locator {
                        excerpts.push(locator.clone());
                    }
                }
            }
            if sources
                .iter()
                .all(|source| source.document_id.is_none() && source.quote.is_none())
            {
                missing_provenance.push(id.clone());
            }
            claims.push(SynthesisClaim {
                memory_id: memory.id,
                content: memory.content,
                verification: memory.verification,
                confidence: memory.confidence,
                source_count: distinct_refs.len(),
                source_excerpts: excerpts,
                // Classified after conflicts are known; never guessed here.
                support: ClaimSupport::Insufficient,
            });
        }

        let shared_terms = if features.is_empty() {
            Vec::new()
        } else {
            let mut shared = features[0].clone();
            for set in &features[1..] {
                shared = shared.intersection(set).cloned().collect();
            }
            shared
                .into_iter()
                .filter(|term| term.chars().count() > 3)
                .take(20)
                .collect()
        };

        let member_set: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
        let mut conflicts = BTreeSet::new();
        for id in &ids {
            for link in self.memory_links(id)? {
                if link.link_type != link_type::CONTRADICTS {
                    continue;
                }
                if member_set.contains(link.from_memory_id.as_str())
                    && member_set.contains(link.to_memory_id.as_str())
                {
                    let pair = if link.from_memory_id <= link.to_memory_id {
                        (link.from_memory_id.clone(), link.to_memory_id.clone())
                    } else {
                        (link.to_memory_id.clone(), link.from_memory_id.clone())
                    };
                    conflicts.insert(pair);
                }
            }
        }

        let conflicts: Vec<(String, String)> = conflicts.into_iter().collect();
        let conflicting: BTreeSet<&str> = conflicts
            .iter()
            .flat_map(|(left, right)| [left.as_str(), right.as_str()])
            .collect();
        for claim in &mut claims {
            claim.support = if conflicting.contains(claim.memory_id.as_str()) {
                ClaimSupport::Conflicting
            } else if claim.source_count >= 2 {
                ClaimSupport::MultipleSources
            } else if claim.source_count == 1 {
                ClaimSupport::Direct
            } else if claim.verification == VerificationStatus::Inference {
                ClaimSupport::Inferred
            } else if claim.verification == VerificationStatus::AiGenerated {
                ClaimSupport::Unsupported
            } else {
                ClaimSupport::Insufficient
            };
        }

        Ok(MemorySynthesis {
            memory_ids: ids,
            claims,
            shared_terms,
            conflicts,
            document_ids: document_ids.into_iter().collect(),
            missing_provenance,
        })
    }
}

// --------------------------------------------------------------- supersede

/// Mark `old_id` as superseded by `new_id` in one transaction.
///
/// The old memory keeps its content and evidence; it gains `valid_to = now`,
/// `verification = outdated`, a `supersedes` link and a revision snapshot. The
/// new memory is never modified. Nothing is deleted.
pub fn supersede_memory(
    store: &mut Store,
    old_id: &str,
    new_id: &str,
    note: Option<&str>,
    actor: &str,
) -> Result<Memory> {
    if old_id == new_id {
        return Err(KhemnoraError::Invalid(
            "a memory cannot supersede itself".to_string(),
        ));
    }
    let tx = store.conn.transaction()?;
    let mut old = read_memory(&tx, old_id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {old_id}")))?;
    let new = read_memory(&tx, new_id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {new_id}")))?;
    if old.archived_at.is_some() {
        return Err(KhemnoraError::Conflict(format!(
            "memory {old_id} is archived"
        )));
    }
    if new.archived_at.is_some() {
        return Err(KhemnoraError::Conflict(format!(
            "memory {new_id} is archived"
        )));
    }

    let now = now_rfc3339();
    old.valid_to = Some(now.clone());
    old.verification = VerificationStatus::Outdated;
    old.updated_at = now.clone();
    old.revision += 1;
    tx.execute(
        "UPDATE memories SET valid_to = ?1, verification = ?2, updated_at = ?3, revision = ?4 \
         WHERE id = ?5",
        params![
            old.valid_to,
            old.verification.as_str(),
            old.updated_at,
            old.revision,
            old.id
        ],
    )?;
    insert_revision(&tx, &old, "supersede", note)?;
    tx.execute(
        "INSERT OR IGNORE INTO memory_links (from_memory_id, to_memory_id, link_type, created_at) \
         VALUES (?1, ?2, ?3, ?4)",
        params![old.id, new.id, link_type::SUPERSEDES, now],
    )?;
    audit(
        &tx,
        actor,
        "memory.supersede",
        "memory",
        Some(&old.id),
        serde_json::json!({ "superseded_by": new.id, "note": note }),
    )?;
    tx.commit()?;
    Ok(old)
}

// --------------------------------------------------------------- explain

/// Compact revision entry for an explanation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RevisionSummary {
    pub revision: i64,
    pub change_kind: String,
    pub note: Option<String>,
    pub changed_at: String,
}

/// Auditable explanation of one memory's current state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryExplanation {
    pub memory: Memory,
    pub temporal_state: TemporalState,
    pub score: MemoryScore,
    pub revision_count: i64,
    pub revisions: Vec<RevisionSummary>,
    pub sources: Vec<MemorySource>,
    pub links: Vec<MemoryLink>,
    /// Id of the memory that superseded this one, when linked.
    pub superseded_by: Option<String>,
    /// Id of the memory this one supersedes, when linked.
    pub supersedes: Option<String>,
}

impl Store {
    /// Explain a memory from stored state: temporal position, score, revisions,
    /// evidence, links and supersession. Returns `None` when the id is unknown.
    pub fn explain_memory(
        &self,
        id: &str,
        policy: &ScoringPolicy,
    ) -> Result<Option<MemoryExplanation>> {
        let Some(memory) = self.get_memory(id)? else {
            return Ok(None);
        };
        let mut revisions: Vec<RevisionSummary> = self
            .memory_revisions(id)?
            .into_iter()
            .map(|revision| RevisionSummary {
                revision: revision.revision,
                change_kind: revision.change_kind,
                note: revision.note,
                changed_at: revision.changed_at,
            })
            .collect();
        let revision_count = revisions.len() as i64;
        revisions.truncate(MAX_EXPLAINED_REVISIONS);

        let links = self.memory_links(id)?;
        let superseded_by = links
            .iter()
            .find(|link| {
                link.link_type == link_type::SUPERSEDES && link.from_memory_id == memory.id
            })
            .map(|link| link.to_memory_id.clone());
        let supersedes = links
            .iter()
            .find(|link| link.link_type == link_type::SUPERSEDES && link.to_memory_id == memory.id)
            .map(|link| link.from_memory_id.clone());

        Ok(Some(MemoryExplanation {
            temporal_state: temporal_state(&memory, &policy.now),
            score: score_memory(&memory, policy),
            revision_count,
            revisions,
            sources: self.memory_sources(id)?,
            links,
            superseded_by,
            supersedes,
            memory,
        }))
    }
}

/// Group scored memories by tag for dashboards and reports.
pub fn utility_by_tag(memories: &[Memory], policy: &ScoringPolicy) -> BTreeMap<String, f64> {
    let mut totals: BTreeMap<String, (f64, usize)> = BTreeMap::new();
    for memory in memories {
        let utility = score_memory(memory, policy).utility;
        for tag in &memory.tags {
            let entry = totals.entry(tag.clone()).or_insert((0.0, 0));
            entry.0 += utility;
            entry.1 += 1;
        }
    }
    totals
        .into_iter()
        .map(|(tag, (sum, count))| (tag, round4(sum / count.max(1) as f64)))
        .collect()
}

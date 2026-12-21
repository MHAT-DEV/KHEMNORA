//! Practical consolidation: cluster related episodes and synthesize a
//! reviewable semantic memory without erasing the originals.
//!
//! The synthesis is always stored as an inference, never as a verified fact.
//! A proposal must be approved and applied explicitly; applying creates the
//! semantic memory and `derived_from` links back to every episode. Reverting
//! archives only the synthesized memory.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::models::{link_type, Memory, MemoryFilter, MemoryKind, NewMemory, VerificationStatus};

use super::{
    content_key, overlap, terms, MemoryLayer, MemoryProposal, MemoryProposalKind,
    NewMemoryProposal, MAX_CONSOLIDATION_CLUSTER,
};

/// One cluster of episodes that could be generalized.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConsolidationCandidate {
    pub member_ids: Vec<String>,
    /// Terms that recur across members, best first.
    pub shared_terms: Vec<String>,
    /// Tags present on more than one member.
    pub shared_tags: Vec<String>,
    /// Deterministic strength in `0.0..=1.0`.
    pub score: f64,
    pub reasons: Vec<String>,
    /// Layer the synthesized memory would use.
    pub suggested_layer: MemoryLayer,
}

/// Counters for one consolidation sweep.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ReflectionConsolidationSummary {
    pub candidates: usize,
    pub proposals: usize,
}

/// Result of proposing one synthesis.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EpisodicSynthesisOutcome {
    pub candidate: ConsolidationCandidate,
    pub proposal: MemoryProposal,
}

const MAX_ANALYZED_EPISODES: usize = 500;
const MAX_SYNTHESIS_SENTENCES: usize = 6;
const MAX_SUMMARY_CHARS: usize = 900;
const CLUSTER_SIMILARITY: f64 = 0.45;
const MAX_PROPOSALS_PER_SWEEP: usize = 8;

const STOPWORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "and",
    "or",
    "but",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "of",
    "to",
    "in",
    "on",
    "at",
    "for",
    "from",
    "with",
    "by",
    "as",
    "it",
    "this",
    "that",
    "these",
    "those",
    "we",
    "i",
    "you",
    "they",
    "he",
    "she",
    "my",
    "our",
    "your",
    "their",
    "not",
    "no",
    "so",
    "แล้ว",
    "และ",
    "หรือ",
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

fn meaningful_terms(text: &str) -> Vec<String> {
    terms(text)
        .into_iter()
        .filter(|term| term.chars().count() > 1 && !is_stopword(term))
        .collect()
}

/// Split text into trimmed sentence-like units.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?' | ';' | '\n' | '。' | '！' | '？') {
            let trimmed = current.trim().to_string();
            if !trimmed.is_empty() {
                out.push(trimmed);
            }
            current.clear();
        }
    }
    let trimmed = current.trim().to_string();
    if !trimmed.is_empty() {
        out.push(trimmed);
    }
    out
}

fn document_frequency(memories: &[Memory]) -> BTreeMap<String, usize> {
    let mut frequency: BTreeMap<String, usize> = BTreeMap::new();
    for memory in memories {
        let unique: BTreeSet<String> = meaningful_terms(&memory.content).into_iter().collect();
        for term in unique {
            *frequency.entry(term).or_insert(0) += 1;
        }
    }
    frequency
}

/// Deterministic extractive summary. Repeated terms and concrete sentences
/// win; the result carries no claim that was not in the source text.
fn summarize(memories: &[Memory], common: &[String]) -> String {
    let frequency = document_frequency(memories);
    let total = memories.len().max(1) as f64;
    let mut scored: Vec<(f64, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    for memory in memories {
        for sentence in sentences(&memory.content) {
            let key = content_key(&sentence);
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            let sentence_terms = meaningful_terms(&sentence);
            if sentence_terms.is_empty() {
                continue;
            }
            let recurrence: f64 = sentence_terms
                .iter()
                .map(|term| frequency.get(term).copied().unwrap_or(0) as f64 / total)
                .sum::<f64>()
                / sentence_terms.len() as f64;
            let common_bonus = sentence_terms
                .iter()
                .filter(|term| common.contains(term))
                .count() as f64
                / sentence_terms.len() as f64;
            let length = (sentence.chars().count() as f64 / 160.0).min(1.0);
            scored.push((
                0.55 * recurrence + 0.3 * common_bonus + 0.15 * length,
                sentence,
            ));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut chosen: Vec<String> = Vec::new();
    let mut chars = 0usize;
    for (_, sentence) in scored {
        if chosen.len() >= MAX_SYNTHESIS_SENTENCES || chars >= MAX_SUMMARY_CHARS {
            break;
        }
        chars += sentence.chars().count() + 3;
        chosen.push(sentence);
    }
    if chosen.is_empty() {
        return memories
            .iter()
            .map(|memory| memory.content.trim())
            .collect::<Vec<_>>()
            .join(" ");
    }
    chosen.join("\n")
}

impl Store {
    /// Find related episodic memories using shared tags and lexical overlap.
    ///
    /// The scan is bounded and deterministic. No LLM is involved and no rows
    /// are changed.
    pub fn find_episodic_candidates(&self, limit: usize) -> Result<Vec<ConsolidationCandidate>> {
        let filter = MemoryFilter {
            kind: Some(MemoryKind::Episodic),
            include_archived: false,
            limit: MAX_ANALYZED_EPISODES,
            ..MemoryFilter::default()
        };
        let memories = self.list_memories(&filter)?;
        let mut used: BTreeSet<usize> = BTreeSet::new();
        let mut candidates = Vec::new();

        for index in 0..memories.len() {
            if used.contains(&index) {
                continue;
            }
            let mut cluster = vec![index];
            for other in index + 1..memories.len() {
                if used.contains(&other) || cluster.len() >= MAX_CONSOLIDATION_CLUSTER {
                    continue;
                }
                let similarity = overlap(&memories[index].content, &memories[other].content);
                let shared_tag = memories[index]
                    .tags
                    .iter()
                    .any(|tag| memories[other].tags.contains(tag));
                if similarity >= CLUSTER_SIMILARITY || shared_tag {
                    cluster.push(other);
                    used.insert(other);
                }
            }
            if cluster.len() < 2 {
                continue;
            }
            used.insert(index);

            let members: Vec<&Memory> = cluster.iter().map(|&i| &memories[i]).collect();
            let mut members = members;
            members.sort_by(|a, b| a.id.cmp(&b.id));
            let member_ids: Vec<String> = members.iter().map(|member| member.id.clone()).collect();
            let mut tag_counts: BTreeMap<String, usize> = BTreeMap::new();
            let mut term_counts: BTreeMap<String, usize> = BTreeMap::new();
            for member in &members {
                for tag in &member.tags {
                    *tag_counts.entry(tag.clone()).or_insert(0) += 1;
                }
                let unique: BTreeSet<String> =
                    meaningful_terms(&member.content).into_iter().collect();
                for term in unique {
                    *term_counts.entry(term).or_insert(0) += 1;
                }
            }
            let mut shared_terms: Vec<(usize, String)> = term_counts
                .into_iter()
                .filter(|(_, count)| *count >= 2)
                .map(|(term, count)| (count, term))
                .collect();
            shared_terms.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            let shared_terms: Vec<String> = shared_terms
                .into_iter()
                .take(8)
                .map(|(_, term)| term)
                .collect();
            let mut shared_tags: Vec<String> = tag_counts
                .into_iter()
                .filter(|(_, count)| *count >= 2)
                .map(|(tag, _)| tag)
                .collect();
            shared_tags.sort();

            let pair_scores: Vec<f64> = members
                .iter()
                .skip(1)
                .map(|member| overlap(&members[0].content, &member.content))
                .collect();
            let average = if pair_scores.is_empty() {
                0.0
            } else {
                pair_scores.iter().sum::<f64>() / pair_scores.len() as f64
            };
            let tag_bonus = (shared_tags.len() as f64 * 0.1).min(0.3);
            let score = (average * 0.7 + tag_bonus + (members.len() as f64 / 20.0).min(0.1))
                .clamp(0.0, 0.98);
            let mut reasons = vec![format!("{} related episodes", members.len())];
            if !shared_tags.is_empty() {
                reasons.push(format!("shared tags: {}", shared_tags.join(", ")));
            }
            if !shared_terms.is_empty() {
                reasons.push(format!("recurring terms: {}", shared_terms.join(", ")));
            }
            reasons.push(format!("average lexical overlap {average:.2}"));

            candidates.push(ConsolidationCandidate {
                member_ids,
                shared_terms,
                shared_tags,
                score,
                reasons,
                suggested_layer: MemoryLayer::Semantic,
            });
        }

        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.member_ids.cmp(&b.member_ids))
        });
        candidates.truncate(limit.min(MAX_PROPOSALS_PER_SWEEP * 4));
        Ok(candidates)
    }

    /// Prepare one episodic synthesis proposal. Nothing is mutated except the
    /// proposal row; originals stay active and linked only after approval.
    pub fn propose_episodic_synthesis(
        &mut self,
        candidate: &ConsolidationCandidate,
        requested_by: &str,
    ) -> Result<MemoryProposal> {
        if candidate.member_ids.len() < 2 {
            return Err(KhemnoraError::Invalid(
                "consolidation needs at least two episodes".to_string(),
            ));
        }
        let mut members: Vec<Memory> = Vec::new();
        for id in &candidate.member_ids {
            let memory = self
                .get_memory(id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
            if memory.kind != MemoryKind::Episodic {
                return Err(KhemnoraError::Invalid(format!(
                    "memory {id} is {}; only episodes consolidate here",
                    memory.kind
                )));
            }
            if memory.archived_at.is_some() {
                return Err(KhemnoraError::Conflict(format!("memory {id} is archived")));
            }
            members.push(memory);
        }
        members.sort_by(|a, b| a.id.cmp(&b.id));
        let member_ids: Vec<String> = members.iter().map(|member| member.id.clone()).collect();

        let common = if candidate.shared_terms.is_empty() {
            let frequency = document_frequency(&members);
            let mut ranked: Vec<(usize, String)> = frequency
                .into_iter()
                .filter(|(term, _)| !is_stopword(term))
                .map(|(term, count)| (count, term))
                .collect();
            ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            ranked.into_iter().take(8).map(|(_, term)| term).collect()
        } else {
            candidate.shared_terms.clone()
        };

        let summary = summarize(&members, &common);
        let average_confidence =
            members.iter().map(|memory| memory.confidence).sum::<f64>() / members.len() as f64;
        let average_importance =
            members.iter().map(|memory| memory.importance).sum::<f64>() / members.len() as f64;

        let mut new = NewMemory::new(
            MemoryKind::Semantic,
            format!(
                "Consolidated from {} episodes (inference):\n{}\nRecurring terms: {}",
                members.len(),
                summary,
                common.join(", ")
            ),
        );
        new.abstraction = Some(format!(
            "Generalization of {} related episodes",
            members.len()
        ));
        new.cue_anchors = common.clone();
        new.verification = VerificationStatus::Inference;
        new.confidence = (average_confidence * 0.7 + candidate.score * 0.2).min(0.85);
        new.importance =
            (average_importance * 0.8 + (members.len() as f64 / 20.0).min(0.15)).min(0.95);
        new.valid_from = members
            .iter()
            .filter_map(|memory| {
                memory
                    .valid_from
                    .clone()
                    .or_else(|| Some(memory.created_at.clone()))
            })
            .min();
        let mut tag_set: BTreeSet<String> = candidate.shared_tags.iter().cloned().collect();
        tag_set.insert("consolidated".to_string());
        new.tags = tag_set.into_iter().collect();
        new.metadata = serde_json::json!({
            "cognitive": {
                "layer": "semantic",
                "derived_from": member_ids,
                "synthesis": "episodic",
                "verification": "inference",
                "candidate_score": candidate.score,
            }
        });

        let mut hasher = Sha256::new();
        for id in &member_ids {
            hasher.update(id.as_bytes());
            hasher.update(b"|");
        }
        let key = format!("consolidate:episodic:{}", hex::encode(hasher.finalize()));
        let rationale = format!(
            "Synthesize {} episodes into semantic knowledge. Evidence: {}. The result is an inference, not a verified fact; originals are retained and linked.",
            members.len(),
            candidate.reasons.join("; ")
        );
        let proposal =
            NewMemoryProposal::new(MemoryProposalKind::Consolidate, rationale, requested_by)
                .with_payload(serde_json::json!({
                    "memory": new,
                    "member_ids": member_ids,
                    "summary": summary,
                    "common_terms": common,
                }))
                .with_confidence(candidate.score)
                .with_idempotency_key(key);
        self.create_memory_proposal(&proposal)
    }

    /// Bounded sweep: propose episodic syntheses for the strongest candidates.
    pub fn propose_episodic_consolidation(
        &mut self,
        limit: usize,
        requested_by: &str,
    ) -> Result<Vec<EpisodicSynthesisOutcome>> {
        let candidates = self.find_episodic_candidates(limit)?;
        let mut outcomes = Vec::new();
        for candidate in candidates
            .into_iter()
            .take(limit.min(MAX_PROPOSALS_PER_SWEEP))
        {
            let proposal = self.propose_episodic_synthesis(&candidate, requested_by)?;
            // Do not report a proposal that was already applied or reverted as
            // fresh work; the idempotent row is still returned for inspection.
            outcomes.push(EpisodicSynthesisOutcome {
                candidate,
                proposal,
            });
        }
        Ok(outcomes)
    }

    /// Remove a `derived_from` association without deleting either memory.
    pub fn unlink_derived_from(&mut self, from: &str, to: &str, actor: &str) -> Result<bool> {
        let removed = self.conn.execute(
            "DELETE FROM memory_links WHERE from_memory_id = ?1 \
             AND to_memory_id = ?2 AND link_type = ?3",
            rusqlite::params![from, to, link_type::DERIVED_FROM],
        )?;
        if removed > 0 {
            self.append_audit(
                actor,
                "memory.unlink",
                "memory",
                Some(from),
                serde_json::json!({ "to": to, "type": link_type::DERIVED_FROM }),
            )?;
        }
        Ok(removed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    fn episode(store: &mut Store, content: &str, tags: &[&str]) -> Memory {
        let mut new = NewMemory::new(MemoryKind::Episodic, content);
        new.tags = tags.iter().map(|tag| tag.to_string()).collect();
        new.verification = VerificationStatus::UserProvided;
        new.confidence = 0.8;
        store.create_memory(&new, "user").unwrap()
    }

    #[test]
    fn clusters_related_episodes_and_preserves_originals() {
        let mut store = store();
        let a = episode(
            &mut store,
            "We decided to use SQLite for the local vault",
            &["architecture"],
        );
        let b = episode(
            &mut store,
            "Decision: the local vault uses SQLite",
            &["architecture"],
        );
        let _unrelated = episode(&mut store, "Lunch was noodles", &["misc"]);

        let candidates = store.find_episodic_candidates(10).unwrap();
        assert_eq!(candidates.len(), 1, "{candidates:?}");
        let mut expected = vec![a.id.clone(), b.id.clone()];
        expected.sort();
        assert_eq!(candidates[0].member_ids, expected);

        let proposal = store
            .propose_episodic_synthesis(&candidates[0], "agent")
            .unwrap();
        assert_eq!(proposal.kind, MemoryProposalKind::Consolidate);
        let synthesized: NewMemory =
            serde_json::from_value(proposal.payload["memory"].clone()).unwrap();
        assert_eq!(synthesized.verification, VerificationStatus::Inference);
        assert!(proposal.payload["member_ids"].as_array().unwrap().len() == 2);

        store
            .review_memory_proposal(&proposal.id, true, "user")
            .unwrap();
        store.apply_memory_proposal(&proposal.id, "agent").unwrap();
        // Originals are still present and active.
        assert!(store
            .get_memory(&a.id)
            .unwrap()
            .unwrap()
            .archived_at
            .is_none());
        assert!(store
            .get_memory(&b.id)
            .unwrap()
            .unwrap()
            .archived_at
            .is_none());
        // One derived semantic memory links back to both.
        let history = store.memory_proposal_history(&proposal.id).unwrap();
        let created: Memory =
            serde_json::from_value(history[0].after.clone().unwrap()["memory"].clone()).unwrap();
        assert_eq!(created.kind, MemoryKind::Semantic);
        let links = store.memory_links(&created.id).unwrap();
        assert_eq!(links.len(), 2);
    }

    #[test]
    fn synthesis_is_idempotent_for_the_same_cluster() {
        let mut store = store();
        episode(
            &mut store,
            "Rust ownership prevents data races in memory",
            &["rust"],
        );
        episode(
            &mut store,
            "Ownership in Rust prevents data races",
            &["rust"],
        );
        let candidates = store.find_episodic_candidates(10).unwrap();
        let first = store
            .propose_episodic_synthesis(&candidates[0], "agent")
            .unwrap();
        let second = store
            .propose_episodic_synthesis(&candidates[0], "agent")
            .unwrap();
        assert_eq!(first.id, second.id);
    }
}

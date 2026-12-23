//! Deterministic topic digests and attribution of model-written summaries.
//!
//! Nothing here calls a model. A digest is built from stored memory text and
//! names the record behind every statement; attribution maps each summary
//! sentence back to the source memories whose vocabulary it uses, and says
//! plainly when it cannot.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::knowledge_integrity::candidate_terms;
use crate::models::Memory;

/// How well a digest statement is backed by stored records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestEvidence {
    /// Taken from one record's own text.
    Direct,
    /// Derived from vocabulary shared by several records.
    Inferred,
    /// Records disagree or the relation is not established.
    Uncertain,
    /// The expected information is absent.
    Missing,
}

/// One digest line with the records behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DigestStatement {
    pub text: String,
    pub source_ids: Vec<String>,
    pub evidence: DigestEvidence,
}

/// A deterministic overview of one memory group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicDigest {
    pub topic: String,
    pub statements: Vec<DigestStatement>,
    pub source_ids: Vec<String>,
    /// Records whose claims may conflict; both sides are kept.
    pub conflicts: Vec<String>,
    pub gaps: Vec<String>,
    /// True when the group was cut to the digest bound.
    pub bounded: bool,
}

/// First sentence, bounded by characters. Falls back to the whole prefix when
/// the text has no sentence punctuation (common in Thai notes).
pub fn first_sentence(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for ch in text.chars() {
        out.push(ch);
        if out.chars().count() >= max_chars {
            break;
        }
        if matches!(ch, '.' | '!' | '?' | '။' | '。') {
            break;
        }
    }
    out.trim().to_string()
}

/// Build a cited overview of `memories`.
///
/// `conflicting_ids` comes from a caller that already classified the group
/// (for example a quality relation); both sides of a conflict stay listed.
pub fn topic_digest(
    topic: &str,
    memories: &[Memory],
    conflicting_ids: &[String],
    max_memories: usize,
) -> TopicDigest {
    let max = max_memories.clamp(1, 50);
    let bounded = memories.len() > max;
    let selected: Vec<&Memory> = memories.iter().take(max).collect();
    let mut statements = Vec::new();
    let mut source_ids = Vec::new();
    let mut term_sources: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut gaps = Vec::new();

    if selected.is_empty() {
        statements.push(DigestStatement {
            text: "No source memories were available.".to_string(),
            source_ids: Vec::new(),
            evidence: DigestEvidence::Missing,
        });
        gaps.push("no source memories".to_string());
    }

    for memory in &selected {
        source_ids.push(memory.id.clone());
        let sentence = first_sentence(&memory.content, 200);
        if sentence.is_empty() {
            statements.push(DigestStatement {
                text: "A source record has no readable content.".to_string(),
                source_ids: vec![memory.id.clone()],
                evidence: DigestEvidence::Missing,
            });
            gaps.push(format!("{} is empty", short_id(&memory.id)));
            continue;
        }
        statements.push(DigestStatement {
            text: sentence,
            source_ids: vec![memory.id.clone()],
            evidence: DigestEvidence::Direct,
        });
        for term in candidate_terms(&memory.content) {
            if term.starts_with('~') || term.chars().count() < 3 {
                continue;
            }
            term_sources
                .entry(term)
                .or_default()
                .push(memory.id.clone());
        }
    }

    let shared: Vec<(String, Vec<String>)> = term_sources
        .into_iter()
        .filter(|(_, ids)| ids.len() >= 2)
        .take(5)
        .collect();
    if !shared.is_empty() {
        let mut ids: Vec<String> = shared
            .iter()
            .flat_map(|(_, ids)| ids.iter().cloned())
            .collect();
        ids.sort();
        ids.dedup();
        statements.push(DigestStatement {
            text: format!(
                "Shared vocabulary: {}",
                shared
                    .iter()
                    .map(|(term, _)| term.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            source_ids: ids,
            evidence: DigestEvidence::Inferred,
        });
    } else if selected.len() > 1 {
        gaps.push("no shared vocabulary; the group may mix topics".to_string());
    }

    if !conflicting_ids.is_empty() {
        statements.push(DigestStatement {
            text: "These records may disagree; both are kept for review.".to_string(),
            source_ids: conflicting_ids.to_vec(),
            evidence: DigestEvidence::Uncertain,
        });
    }
    if bounded {
        gaps.push(format!("group was cut to {max} memories"));
    }
    source_ids.sort();
    source_ids.dedup();
    TopicDigest {
        topic: topic.to_string(),
        statements,
        source_ids,
        conflicts: conflicting_ids.to_vec(),
        gaps,
        bounded,
    }
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// How far a summary sentence is supported by the source records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementSupport {
    /// Most of the sentence's vocabulary occurs in the cited records.
    Direct,
    /// Some of it occurs; the rest may be the model's phrasing or inference.
    Partial,
    /// No record shares enough vocabulary; do not present it as sourced.
    Unsupported,
}

/// One summary sentence with its best source records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttributedStatement {
    pub text: String,
    pub source_ids: Vec<String>,
    pub support: StatementSupport,
    /// Terms that were actually found in the cited records.
    pub matched_terms: Vec<String>,
}

/// Split prose into sentences, keeping Thai and CJK text that has no spaces.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?' | '\n' | '။' | '。') {
            let sentence = current.trim();
            if !sentence.is_empty() {
                out.push(sentence.to_string());
            }
            current.clear();
        }
    }
    let tail = current.trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// Very common words carry no attribution signal.
const ATTRIBUTION_STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "is", "are", "was", "were", "of", "to", "in", "on", "for", "at",
    "from", "by", "with", "this", "that", "it", "as", "be", "been", "has", "have", "had",
];

fn attribution_terms(text: &str) -> BTreeSet<String> {
    candidate_terms(text)
        .into_iter()
        .filter(|term| {
            !term.starts_with('~')
                && term.chars().count() > 1
                && !ATTRIBUTION_STOPWORDS.contains(&term.as_str())
        })
        .collect()
}

/// Map each summary sentence to the source records whose terms it uses.
///
/// This is a vocabulary check, not factual verification: a sentence can reuse
/// words and still be wrong. `Unsupported` means the opposite is certain: no
/// source supports the wording, so it must not be shown as sourced.
pub fn attribute_summary(summary: &str, sources: &[Memory]) -> Vec<AttributedStatement> {
    let source_terms: Vec<(String, BTreeSet<String>)> = sources
        .iter()
        .map(|memory| (memory.id.clone(), attribution_terms(&memory.content)))
        .collect();
    let mut out = Vec::new();
    for sentence in sentences(summary) {
        let terms = attribution_terms(&sentence);
        let mut scored: Vec<(String, f64, Vec<String>)> = Vec::new();
        for (id, stored) in &source_terms {
            let matched: Vec<String> = terms.intersection(stored).cloned().collect();
            if matched.is_empty() {
                continue;
            }
            let coverage = matched.len() as f64 / terms.len().max(1) as f64;
            scored.push((id.clone(), coverage, matched));
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let best = scored.first().map(|row| row.1).unwrap_or(0.0);
        let support = if best >= 0.75 {
            StatementSupport::Direct
        } else if best >= 0.4 {
            StatementSupport::Partial
        } else {
            StatementSupport::Unsupported
        };
        let chosen: Vec<&(String, f64, Vec<String>)> = scored
            .iter()
            .filter(|row| row.1 + 0.05 >= best && row.1 >= 0.4)
            .take(3)
            .collect();
        let mut matched_terms: Vec<String> = chosen
            .iter()
            .flat_map(|row| row.2.iter().cloned())
            .collect();
        matched_terms.sort();
        matched_terms.dedup();
        out.push(AttributedStatement {
            text: sentence,
            source_ids: chosen.iter().map(|row| row.0.clone()).collect(),
            support,
            matched_terms: matched_terms.into_iter().take(8).collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MemoryKind;

    fn memory(id: &str, content: &str) -> Memory {
        Memory {
            id: id.to_string(),
            kind: MemoryKind::Semantic,
            content: content.to_string(),
            abstraction: None,
            cue_anchors: Vec::new(),
            confidence: 0.5,
            verification: crate::models::VerificationStatus::Unverified,
            importance: 0.5,
            valid_from: None,
            valid_to: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            archived_at: None,
            revision: 1,
            tags: Vec::new(),
            metadata: serde_json::Value::Null,
        }
    }

    #[test]
    fn digest_cites_records_and_separates_evidence_kinds() {
        let memories = vec![
            memory("mem_a", "The release train departs Friday at noon."),
            memory("mem_b", "The release train uses platform four."),
            memory("mem_c", ""),
        ];
        let digest = topic_digest("release train", &memories, &["mem_b".to_string()], 10);
        assert_eq!(digest.source_ids, vec!["mem_a", "mem_b", "mem_c"]);
        assert!(digest.statements.iter().any(|row| {
            row.evidence == DigestEvidence::Direct && row.source_ids == vec!["mem_a"]
        }));
        assert!(digest
            .statements
            .iter()
            .any(|row| row.evidence == DigestEvidence::Inferred));
        assert!(digest.statements.iter().any(
            |row| row.evidence == DigestEvidence::Uncertain && row.source_ids == vec!["mem_b"]
        ));
        assert!(digest
            .statements
            .iter()
            .any(|row| row.evidence == DigestEvidence::Missing));
        assert!(!digest.gaps.is_empty());
        assert!(!digest.bounded);
    }

    #[test]
    fn digest_is_bounded_and_says_so() {
        let memories: Vec<Memory> = (0..5)
            .map(|index| memory(&format!("mem_{index}"), "The release train departs Friday."))
            .collect();
        let digest = topic_digest("release train", &memories, &[], 2);
        assert!(digest.bounded);
        assert_eq!(digest.source_ids.len(), 2);
        assert!(digest.gaps.iter().any(|gap| gap.contains("cut to 2")));
    }

    #[test]
    fn attribution_cites_supported_sentences_and_flags_unsupported_ones() {
        let sources = vec![
            memory("mem_a", "The release train departs Friday at noon."),
            memory("mem_b", "The release train uses platform four."),
        ];
        let summary = "The release train departs Friday at noon. A submarine patrols the harbor.";
        let rows = attribute_summary(summary, &sources);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].support, StatementSupport::Direct);
        assert_eq!(rows[0].source_ids, vec!["mem_a"]);
        assert!(rows[0].matched_terms.contains(&"release".to_string()));
        assert_eq!(rows[1].support, StatementSupport::Unsupported);
        assert!(rows[1].source_ids.is_empty());
    }

    #[test]
    fn attribution_reports_partial_support_instead_of_certainty() {
        let sources = vec![memory("mem_a", "The release train departs Friday at noon.")];
        let rows = attribute_summary(
            "The release train departs Friday at noon from platform four.",
            &sources,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].support, StatementSupport::Partial);
        assert_eq!(rows[0].source_ids, vec!["mem_a"]);
    }
}

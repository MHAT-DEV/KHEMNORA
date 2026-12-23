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

/// One claim split from a summary sentence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttributedClaim {
    pub text: String,
    pub support: StatementSupport,
    pub source_ids: Vec<String>,
    /// Weighted share of the claim's terms covered by the cited records.
    pub coverage: f64,
    pub matched_terms: Vec<String>,
    /// Distinctive terms that no record contains.
    pub unmatched_terms: Vec<String>,
    /// True when no single record covered the claim and several were combined.
    pub combined: bool,
}

/// Short span from one cited record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceExcerpt {
    pub source_id: String,
    pub excerpt: String,
}

/// One summary sentence with its best source records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttributedStatement {
    pub text: String,
    pub source_ids: Vec<String>,
    pub support: StatementSupport,
    /// Terms that were actually found in the cited records.
    pub matched_terms: Vec<String>,
    /// Weighted share of the sentence's claim terms covered by the sources.
    #[serde(default)]
    pub coverage: f64,
    /// Claim-level breakdown, so a combined sentence is visible as combined.
    #[serde(default)]
    pub claims: Vec<AttributedClaim>,
    /// True when several records had to be combined to cover the sentence.
    #[serde(default)]
    pub combined_sources: bool,
    /// True when the cited records make opposite claims; both sides are kept.
    #[serde(default)]
    pub conflicting_sources: bool,
    /// True when a matching record is outside its valid time.
    #[serde(default)]
    pub outdated_source: bool,
    #[serde(default)]
    pub source_excerpts: Vec<SourceExcerpt>,
    /// Distinctive sentence terms that no record contains.
    #[serde(default)]
    pub unmatched_terms: Vec<String>,
    /// One-line, user-readable reason for this attribution.
    #[serde(default)]
    pub explanation: String,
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

/// Folded word and character-bigram terms.
///
/// Combining marks stay inside the token, so a Thai word is not cut at its
/// vowel or tone mark. Long non-ASCII runs also contribute bigrams, which makes
/// two spellings of the same Thai phrase comparable without a dictionary.
fn attribution_tokens(text: &str) -> BTreeSet<String> {
    let folded = crate::knowledge::fold_for_match(text);
    let mut out: BTreeSet<String> = BTreeSet::new();
    let mut current = String::new();
    for c in folded.chars() {
        if c.is_alphanumeric() || c == '_' || crate::knowledge::is_combining_mark(c) {
            current.push(c);
        } else if !current.is_empty() {
            out.insert(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.insert(current);
    }
    let extras: Vec<String> = out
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
    out.extend(extras);
    out
}

fn attribution_terms(text: &str) -> BTreeSet<String> {
    attribution_tokens(text)
        .into_iter()
        .filter(|term| term.chars().count() > 1 && !ATTRIBUTION_STOPWORDS.contains(&term.as_str()))
        .collect()
}

/// Light, deterministic English folding. Thai and bigram terms are unchanged.
fn canonical_term(term: &str) -> String {
    if term.starts_with('~') || !term.is_ascii() {
        return term.to_string();
    }
    let mut value = term.to_string();
    if value.len() > 4 && value.ends_with("ies") {
        value.truncate(value.len() - 3);
        value.push('y');
    } else if value.len() > 3 && value.ends_with('s') && !value.ends_with("ss") {
        value.pop();
    }
    if value.len() > 5 && value.ends_with("ing") {
        value.truncate(value.len() - 3);
    } else if value.len() > 4 && value.ends_with("ed") {
        value.truncate(value.len() - 2);
    }
    if value.len() > 3 && value.ends_with("ly") {
        value.truncate(value.len() - 2);
    }
    let bytes = value.as_bytes();
    if value.len() > 2
        && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
        && bytes[bytes.len() - 1].is_ascii_alphabetic()
    {
        value.pop();
    }
    value
}

/// Canonical term -> one original spelling, for display.
fn claim_terms(text: &str) -> BTreeMap<String, String> {
    let mut terms = BTreeMap::new();
    for term in attribution_terms(text) {
        terms.entry(canonical_term(&term)).or_insert(term);
    }
    terms
}

fn is_distinctive(canonical: &str, df: &BTreeMap<String, usize>, source_count: usize) -> bool {
    if source_count <= 1 {
        return true;
    }
    df.get(canonical).copied().unwrap_or(0) * 2 <= source_count
}

/// IDf-like weight: a term shared by most records says little, and a term no
/// record contains is weighted too so an invented fact lowers coverage.
fn term_weight(canonical: &str, df: &BTreeMap<String, usize>, source_count: usize) -> f64 {
    if source_count <= 1 {
        return 1.0;
    }
    let df = df.get(canonical).copied().unwrap_or(0).max(1) as f64;
    let idf = (1.0 + source_count as f64 / df).ln();
    if df * 2.0 > source_count as f64 {
        idf * 0.25
    } else {
        idf
    }
}

/// Split a sentence into the claims a reader can check separately.
fn split_claims(sentence: &str) -> Vec<String> {
    let mut text = sentence.trim().to_string();
    for separator in [
        "; ",
        " and ",
        " but ",
        " while ",
        " whereas ",
        " because ",
        ", and ",
        ", but ",
    ] {
        text = text.replace(separator, "\u{1f}");
    }
    text.split('\u{1f}')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// One source record prepared for attribution.
struct AttributionSource {
    id: String,
    content: String,
    terms: BTreeSet<String>,
    numbers: BTreeSet<String>,
    negated: bool,
    outdated: bool,
}

fn attribution_source(memory: &Memory) -> AttributionSource {
    let folded = crate::knowledge::fold_for_match(&memory.content);
    let tokens: BTreeSet<String> = folded
        .split(|c: char| !(c.is_alphanumeric() || crate::knowledge::is_combining_mark(c)))
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect();
    let numbers: BTreeSet<String> = tokens
        .iter()
        .filter_map(|token| token.parse::<f64>().ok())
        .map(|value| format!("{value}"))
        .collect();
    const NEGATIONS: &[&str] = &[
        "not", "no", "never", "none", "cannot", "without", "isn", "aren", "doesn", "don", "didn",
        "wasn", "weren",
    ];
    let negated = tokens
        .iter()
        .any(|token| NEGATIONS.contains(&token.as_str()))
        || folded.contains("ไม่");
    let outdated = memory
        .valid_to
        .as_deref()
        .is_some_and(|to| to < crate::now_rfc3339().as_str())
        || folded.contains("no longer")
        || folded.contains("previously");
    AttributionSource {
        id: memory.id.clone(),
        content: memory.content.clone(),
        terms: attribution_terms(&memory.content)
            .into_iter()
            .map(|term| canonical_term(&term))
            .collect(),
        numbers,
        negated,
        outdated,
    }
}

/// Do two cited records make opposite claims?
///
/// Shared vocabulary plus opposite polarity, or shared vocabulary plus
/// different numbers, is a conflict signal. It is not a proof: the two sides
/// are kept for review instead of picking a winner.
fn sources_conflict(cited: &[&AttributionSource]) -> bool {
    for (index, left) in cited.iter().enumerate() {
        for right in &cited[index + 1..] {
            let shared = left
                .terms
                .intersection(&right.terms)
                .filter(|term| term.chars().count() > 2 && !term.starts_with('~'))
                .count();
            if shared >= 2 && left.negated != right.negated {
                return true;
            }
            if shared >= 2
                && !left.numbers.is_empty()
                && !right.numbers.is_empty()
                && left.numbers != right.numbers
            {
                return true;
            }
        }
    }
    false
}

fn source_excerpt(source: &AttributionSource, terms: &BTreeMap<String, String>) -> String {
    let wanted: BTreeSet<String> = terms.keys().cloned().collect();
    let best = sentences(&source.content)
        .into_iter()
        .max_by_key(|sentence| {
            attribution_terms(sentence)
                .into_iter()
                .map(|term| canonical_term(&term))
                .filter(|term| wanted.contains(term))
                .count()
        })
        .unwrap_or_default();
    crate::ai::truncate_chars(best.trim(), 160)
}

/// Attribute one claim to sources, with weighted, distinctive-term matching.
fn attribute_claim(
    text: &str,
    sources: &[AttributionSource],
    df: &BTreeMap<String, usize>,
) -> AttributedClaim {
    let terms = claim_terms(text);
    let source_count = sources.len();
    let total: f64 = terms
        .keys()
        .map(|term| term_weight(term, df, source_count))
        .sum();
    let mut scored: Vec<(String, f64, BTreeSet<String>)> = Vec::new();
    for source in sources {
        let matched: BTreeSet<String> = terms
            .keys()
            .filter(|term| source.terms.contains(*term))
            .cloned()
            .collect();
        if matched.is_empty() {
            continue;
        }
        let covered: f64 = matched
            .iter()
            .map(|term| term_weight(term, df, source_count))
            .sum();
        scored.push((
            source.id.clone(),
            if total > 0.0 { covered / total } else { 0.0 },
            matched,
        ));
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let best = scored.first().map(|row| row.1).unwrap_or(0.0);
    let distinctive = scored.iter().any(|(_, _, matched)| {
        matched
            .iter()
            .any(|term| is_distinctive(term, df, source_count))
    });
    let best_distinctive = scored.first().is_some_and(|(_, _, matched)| {
        matched
            .iter()
            .any(|term| is_distinctive(term, df, source_count))
    });
    // A disagreement with the best-matching record is evidence worth showing
    // even when the shared words alone are generic. Both sides are kept.
    let conflicting_with_best = scored.first().and_then(|(best_id, _, _)| {
        let best_profile = sources.iter().find(|source| &source.id == best_id)?;
        scored.iter().skip(1).find_map(|(other_id, _, _)| {
            let other = sources.iter().find(|source| &source.id == other_id)?;
            sources_conflict(&[best_profile, other]).then(|| other_id.clone())
        })
    });
    let mut source_ids: Vec<String> = Vec::new();
    let mut support = StatementSupport::Unsupported;
    let mut combined = false;
    let mut coverage = best;
    if source_count > 0 && (source_count == 1 || distinctive || conflicting_with_best.is_some()) {
        if let Some(other) = &conflicting_with_best {
            if best >= 0.4 {
                support = StatementSupport::Partial;
                source_ids = vec![scored[0].0.clone(), other.clone()];
                source_ids.sort();
                coverage = best;
            }
        }
        if support == StatementSupport::Unsupported {
            if best >= 0.75 && (source_count == 1 || best_distinctive) {
                support = StatementSupport::Direct;
                for (id, score, _) in &scored {
                    if *score + 0.1 >= best && source_ids.len() < 3 {
                        source_ids.push(id.clone());
                    }
                }
            } else {
                let mut covered: BTreeSet<String> = BTreeSet::new();
                for (id, _, matched) in &scored {
                    if matched.is_subset(&covered) {
                        continue;
                    }
                    source_ids.push(id.clone());
                    covered.extend(matched.iter().cloned());
                    let union: f64 = covered
                        .iter()
                        .map(|term| term_weight(term, df, source_count))
                        .sum();
                    if total > 0.0 && union / total >= 0.75 {
                        break;
                    }
                    if source_ids.len() >= 3 {
                        break;
                    }
                }
                let union: f64 = covered
                    .iter()
                    .map(|term| term_weight(term, df, source_count))
                    .sum();
                coverage = if total > 0.0 { union / total } else { 0.0 };
                let union_distinctive = covered
                    .iter()
                    .any(|term| is_distinctive(term, df, source_count));
                if source_ids.len() > 1 && coverage >= 0.75 && union_distinctive {
                    support = StatementSupport::Partial;
                    combined = true;
                } else if best >= 0.4 && (source_count == 1 || best_distinctive) {
                    support = StatementSupport::Partial;
                    source_ids = scored
                        .iter()
                        .filter(|row| row.1 >= 0.4)
                        .take(3)
                        .map(|row| row.0.clone())
                        .collect();
                    coverage = best;
                } else {
                    source_ids.clear();
                    coverage = 0.0;
                }
            }
        }
    }
    let cited: BTreeSet<&str> = source_ids.iter().map(String::as_str).collect();
    let mut matched_terms: Vec<String> = scored
        .iter()
        .filter(|row| cited.contains(row.0.as_str()))
        .flat_map(|row| row.2.iter().filter_map(|term| terms.get(term).cloned()))
        .collect();
    matched_terms.sort();
    matched_terms.dedup();
    let all_matched: BTreeSet<String> = scored
        .iter()
        .flat_map(|row| row.2.iter().cloned())
        .collect();
    let mut unmatched_terms: Vec<String> = terms
        .iter()
        .filter(|(term, _)| !all_matched.contains(*term))
        .map(|(_, original)| original.clone())
        .collect();
    unmatched_terms.sort();
    unmatched_terms.dedup();
    unmatched_terms.truncate(8);
    if support == StatementSupport::Direct
        && terms
            .iter()
            .any(|(term, _)| !all_matched.contains(term) && is_distinctive(term, df, source_count))
    {
        // A word no record contains means part of the sentence is the model's
        // own addition; that cannot stay a direct citation.
        support = StatementSupport::Partial;
    }
    AttributedClaim {
        text: text.to_string(),
        support,
        source_ids,
        coverage,
        matched_terms,
        unmatched_terms,
        combined,
    }
}

/// Map each summary sentence to the source records whose terms it uses.
///
/// This is a vocabulary check, not factual verification: a sentence can reuse
/// words and still be wrong. It works per claim: a sentence assembled from
/// several records is reported as partial and combined, generic shared words
/// alone never attribute a source, and conflicting or outdated records are
/// flagged with both sides kept.
pub fn attribute_summary(summary: &str, sources: &[Memory]) -> Vec<AttributedStatement> {
    let profiles: Vec<AttributionSource> = sources.iter().map(attribution_source).collect();
    let mut df: BTreeMap<String, usize> = BTreeMap::new();
    for profile in &profiles {
        for term in &profile.terms {
            *df.entry(term.clone()).or_insert(0) += 1;
        }
    }
    let mut out = Vec::new();
    for sentence in sentences(summary) {
        let claims: Vec<AttributedClaim> = split_claims(&sentence)
            .iter()
            .map(|claim| attribute_claim(claim, &profiles, &df))
            .collect();
        let mut source_ids: Vec<String> = Vec::new();
        for claim in &claims {
            for id in &claim.source_ids {
                if !source_ids.contains(id) && source_ids.len() < 5 {
                    source_ids.push(id.clone());
                }
            }
        }
        let cited: Vec<&AttributionSource> = profiles
            .iter()
            .filter(|profile| source_ids.contains(&profile.id))
            .collect();
        let conflicting_sources = sources_conflict(&cited);
        let outdated_source = cited.iter().any(|profile| profile.outdated);
        let combined_sources = claims.iter().any(|claim| claim.combined);
        let mut support = if !claims.is_empty()
            && claims
                .iter()
                .all(|claim| claim.support == StatementSupport::Direct)
        {
            StatementSupport::Direct
        } else if claims.iter().any(|claim| !claim.source_ids.is_empty()) {
            StatementSupport::Partial
        } else {
            StatementSupport::Unsupported
        };
        if support == StatementSupport::Direct
            && (conflicting_sources
                || (outdated_source && cited.iter().all(|profile| profile.outdated)))
        {
            support = StatementSupport::Partial;
        }
        let coverage = if claims.is_empty() {
            0.0
        } else {
            claims.iter().map(|claim| claim.coverage).sum::<f64>() / claims.len() as f64
        };
        let mut matched_terms: Vec<String> = claims
            .iter()
            .flat_map(|claim| claim.matched_terms.iter().cloned())
            .collect();
        matched_terms.sort();
        matched_terms.dedup();
        matched_terms.truncate(8);
        let mut unmatched_terms: Vec<String> = claims
            .iter()
            .flat_map(|claim| claim.unmatched_terms.iter().cloned())
            .collect();
        unmatched_terms.sort();
        unmatched_terms.dedup();
        unmatched_terms.truncate(8);
        let mut explanation = if sources.is_empty() {
            "Unsupported: no source records were provided.".to_string()
        } else if support == StatementSupport::Unsupported {
            format!(
                "Unsupported: no distinctive term of this sentence occurs in the {} \
                 source record(s); shared generic words are not evidence.",
                sources.len()
            )
        } else if conflicting_sources {
            "Records disagree on this statement (opposite polarity or different numbers); \
             both sides are cited and it is not verified."
                .to_string()
        } else if combined_sources {
            format!(
                "Partly sourced: the sentence combines claims from {} records; \
                 no single record covers it.",
                source_ids.len()
            )
        } else if outdated_source {
            "Partly sourced: the matching record is outside its valid time; treat it \
             as historical, not current."
                .to_string()
        } else if support == StatementSupport::Direct {
            format!(
                "Sourced: {:.0}% of weighted claim terms occur in {}.",
                coverage * 100.0,
                source_ids.join(", ")
            )
        } else {
            format!(
                "Partly sourced: {:.0}% of weighted claim terms occur in the cited records.",
                coverage * 100.0
            )
        };
        if !unmatched_terms.is_empty() {
            explanation.push_str(&format!(
                " Unmatched terms: {}.",
                unmatched_terms.join(", ")
            ));
        }
        let sentence_terms = claim_terms(&sentence);
        let source_excerpts: Vec<SourceExcerpt> = cited
            .iter()
            .filter_map(|profile| {
                let excerpt = source_excerpt(profile, &sentence_terms);
                if excerpt.is_empty() {
                    None
                } else {
                    Some(SourceExcerpt {
                        source_id: profile.id.clone(),
                        excerpt,
                    })
                }
            })
            .collect();
        out.push(AttributedStatement {
            text: sentence,
            source_ids,
            support,
            matched_terms,
            coverage,
            claims,
            combined_sources,
            conflicting_sources,
            outdated_source,
            source_excerpts,
            unmatched_terms,
            explanation,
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

    #[test]
    fn generic_shared_vocabulary_alone_never_attributes_a_source() {
        let sources = vec![
            memory("mem_a", "The system uses data for backups."),
            memory("mem_b", "The system uses data for billing."),
        ];
        let rows = attribute_summary("The system uses data.", &sources);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].support, StatementSupport::Unsupported);
        assert!(rows[0].source_ids.is_empty(), "{:?}", rows[0]);
        assert!(rows[0].explanation.contains("generic"));
    }

    #[test]
    fn contradictory_sources_are_both_kept_and_not_called_verified() {
        let sources = vec![
            memory("mem_a", "The deploy window is Friday."),
            memory("mem_b", "The deploy window is not Friday."),
        ];
        let rows = attribute_summary("The deploy window is Friday.", &sources);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].support, StatementSupport::Partial);
        assert!(rows[0].conflicting_sources);
        assert_eq!(rows[0].source_ids.len(), 2, "{:?}", rows[0]);
    }

    #[test]
    fn numeric_disagreement_is_a_conflict_not_a_winner() {
        let sources = vec![
            memory("mem_a", "The API limit is 100 requests."),
            memory("mem_b", "The API limit is 200 requests."),
        ];
        let rows = attribute_summary("The API limit is 100 requests.", &sources);
        assert_eq!(rows[0].support, StatementSupport::Partial);
        assert!(rows[0].conflicting_sources);
        assert_eq!(rows[0].source_ids.len(), 2);
    }

    #[test]
    fn a_combined_sentence_names_more_than_one_source() {
        let sources = vec![
            memory("mem_a", "The release train departs Friday."),
            memory("mem_b", "The release train leaves from platform four."),
        ];
        let rows = attribute_summary(
            "The release train departs Friday from platform four.",
            &sources,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].support, StatementSupport::Partial);
        assert!(rows[0].combined_sources, "{:?}", rows[0]);
        assert_eq!(rows[0].source_ids.len(), 2);
        assert!(!rows[0].source_excerpts.is_empty());
    }

    #[test]
    fn an_invented_fact_downgrades_an_otherwise_matching_sentence() {
        let sources = vec![memory(
            "mem_a",
            "The release train departs Friday from platform four.",
        )];
        let rows = attribute_summary(
            "The release train departs Friday from platform nine.",
            &sources,
        );
        assert_eq!(rows[0].support, StatementSupport::Partial);
        assert!(rows[0].unmatched_terms.contains(&"nine".to_string()));
    }

    #[test]
    fn thai_and_english_paraphrases_are_not_falsely_attributed() {
        let thai = vec![memory("mem_th", "รถไฟออกจากสถานีในวันศุกร์")];
        let english_summary = attribute_summary("The train departs on Friday.", &thai);
        assert_eq!(english_summary[0].support, StatementSupport::Unsupported);
        assert!(english_summary[0].source_ids.is_empty());

        let english = vec![memory("mem_en", "The train departs on Friday.")];
        let thai_summary = attribute_summary("รถไฟออกจากสถานีในวันศุกร์", &english);
        assert_eq!(thai_summary[0].support, StatementSupport::Unsupported);
        assert!(thai_summary[0].source_ids.is_empty());
    }

    #[test]
    fn thai_punctuation_and_spacing_do_not_break_matching() {
        let sources = vec![memory("mem_th", "รถไฟออกจากสถานีในวันศุกร์")];
        let rows = attribute_summary("รถไฟออกจากสถานีฯ ในวันศุกร์", &sources);
        assert_ne!(
            rows[0].support,
            StatementSupport::Unsupported,
            "{:?}",
            rows[0]
        );
        assert_eq!(rows[0].source_ids, vec!["mem_th"]);
    }

    #[test]
    fn an_outdated_source_is_flagged_as_historical() {
        let mut stale = memory("mem_old", "The server is in Bangkok.");
        stale.valid_to = Some("2020-01-01T00:00:00Z".to_string());
        let rows = attribute_summary("The server is in Bangkok.", &[stale]);
        assert_eq!(rows[0].source_ids, vec!["mem_old"]);
        assert!(rows[0].outdated_source);
        assert_eq!(rows[0].support, StatementSupport::Partial);
    }
}

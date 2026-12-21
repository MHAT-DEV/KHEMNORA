//! Candidate extraction, attention scoring, layer classification and encoding.

use std::collections::BTreeMap;

use crate::models::{Entity, Memory};
use crate::now_rfc3339;

use super::{
    content_key, normalize_content, overlap, unit, AttentionContext, AttentionScore,
    CandidateSource, Classification, EncodePlan, MemoryCandidate, MemoryLayer,
    MAX_CANDIDATES_PER_OBSERVATION,
};

/// Cues are matched case-insensitively. Multi-word English cues match as
/// substrings of the folded text; Thai cues need no word boundaries.
const PROCEDURAL_CUES: &[&str] = &[
    "how to",
    "step ",
    "steps",
    "procedure",
    "workflow",
    "run ",
    "command",
    "install",
    "configure",
    "config ",
    "script",
    "instructions",
    "วิธี",
    "ขั้นตอน",
    "คำสั่ง",
    "ติดตั้ง",
    "ตั้งค่า",
    "ทำอย่างไร",
];

const EPISODIC_CUES: &[&str] = &[
    "today",
    "yesterday",
    "tomorrow",
    "last ",
    "this morning",
    "we met",
    "i met",
    "we decided",
    "i decided",
    "happened",
    "conversation",
    "session",
    "episode",
    "during ",
    "after ",
    "วันนี้",
    "เมื่อวาน",
    "พรุ่งนี้",
    "ตัดสินใจ",
    "เกิดขึ้น",
    "เคย",
    "บทสนทนา",
    "ระหว่าง",
];

const SEMANTIC_CUES: &[&str] = &[
    " is ",
    " are ",
    " means ",
    " refers to ",
    " defined as ",
    " always ",
    " never ",
    "fact",
    "concept",
    "because",
    "คือ",
    "หมายถึง",
    "ความจริง",
    "มักจะ",
    "เสมอ",
    "ไม่เคย",
    "เพราะ",
];

const WORKING_CUES: &[&str] = &[
    "todo",
    "currently",
    "right now",
    "pending",
    "next step",
    "hypothesis",
    "question",
    "open question",
    "remember to",
    "waiting",
    "in progress",
    "ตอนนี้",
    "กำลัง",
    "คำถาม",
    "สมมติฐาน",
    "รอ",
    "ต่อไป",
    "ค้าง",
];

const SALIENCE_CUES: &[&str] = &[
    "must",
    "never",
    "always",
    "important",
    "critical",
    "decided",
    "require",
    "ต้อง",
    "ห้าม",
    "ทุกครั้ง",
    "สำคัญ",
    "ตัดสินใจ",
];

fn folded(text: &str) -> String {
    format!(" {} ", text.to_lowercase())
}

fn cue_hits(text: &str, cues: &[&str]) -> Vec<String> {
    let folded = folded(text);
    cues.iter()
        .filter(|cue| folded.contains(&cue.to_lowercase()))
        .map(|cue| cue.trim().to_string())
        .collect()
}

/// Classify a candidate into a cognitive layer using explicit hints and local
/// language cues. The result is advisory: it carries every plausible layer and
/// never upgrades a memory's verification state.
pub fn classify_candidate(content: &str, hint: Option<MemoryLayer>) -> Classification {
    let text = content.trim();
    let mut scores: BTreeMap<MemoryLayer, f64> =
        MemoryLayer::ALL.iter().map(|layer| (*layer, 0.1)).collect();
    let mut reasons: Vec<String> = Vec::new();

    if let Some(hint) = hint {
        *scores.get_mut(&hint).expect("every layer is scored") += 0.45;
        reasons.push(format!("explicit layer hint: {hint}"));
    }

    let procedural = cue_hits(text, PROCEDURAL_CUES);
    if !procedural.is_empty() {
        *scores.get_mut(&MemoryLayer::Procedural).expect("scored") +=
            0.12 * procedural.len().min(3) as f64;
        reasons.push(format!("procedural cues: {}", procedural.join(", ")));
    }
    let episodic = cue_hits(text, EPISODIC_CUES);
    if !episodic.is_empty() {
        *scores.get_mut(&MemoryLayer::Episodic).expect("scored") +=
            0.12 * episodic.len().min(3) as f64;
        reasons.push(format!("episodic cues: {}", episodic.join(", ")));
    }
    let semantic = cue_hits(text, SEMANTIC_CUES);
    if !semantic.is_empty() {
        *scores.get_mut(&MemoryLayer::Semantic).expect("scored") +=
            0.1 * semantic.len().min(3) as f64;
        reasons.push(format!("semantic cues: {}", semantic.join(", ")));
    }
    let working = cue_hits(text, WORKING_CUES);
    if !working.is_empty() {
        *scores.get_mut(&MemoryLayer::Working).expect("scored") +=
            0.14 * working.len().min(3) as f64;
        reasons.push(format!("working cues: {}", working.join(", ")));
    }
    if text.ends_with('?') || text.contains("？") {
        *scores.get_mut(&MemoryLayer::Working).expect("scored") += 0.18;
        reasons.push("question form".to_string());
    }
    if text.chars().any(|c| c.is_ascii_digit()) {
        *scores.get_mut(&MemoryLayer::Episodic).expect("scored") += 0.04;
    }

    for score in scores.values_mut() {
        *score = unit(*score);
    }

    // Ties prefer semantic knowledge, then episodes, procedures, working notes.
    fn tie_rank(layer: MemoryLayer) -> usize {
        match layer {
            MemoryLayer::Semantic => 0,
            MemoryLayer::Episodic => 1,
            MemoryLayer::Procedural => 2,
            MemoryLayer::Working => 3,
        }
    }
    let mut ranked: Vec<MemoryLayer> = MemoryLayer::ALL.to_vec();
    ranked.sort_by(|a, b| {
        scores[b]
            .total_cmp(&scores[a])
            .then_with(|| tie_rank(*a).cmp(&tie_rank(*b)))
    });
    let layer = ranked[0];
    let top = scores[&layer];
    let second = scores[&ranked[1]];
    let confidence = unit((top - second) * 2.0 + top * 0.5 + 0.1);
    let alternatives = ranked
        .into_iter()
        .skip(1)
        .filter(|candidate| scores[candidate] >= second && second > 0.1)
        .collect();

    Classification {
        layer,
        confidence,
        scores,
        reasons,
        alternatives,
    }
}

fn salience_markers(text: &str) -> (f64, Vec<String>) {
    let mut reasons = Vec::new();
    let hits = cue_hits(text, SALIENCE_CUES);
    let mut score = 0.0;
    if !hits.is_empty() {
        score += 0.2 * hits.len().min(3) as f64;
        reasons.push(format!("salience cues: {}", hits.join(", ")));
    }
    if text.chars().any(|c| c.is_ascii_digit()) {
        score += 0.08;
        reasons.push("contains quantities or dates".to_string());
    }
    if text.ends_with('?') || text.contains("？") {
        score += 0.1;
        reasons.push("unresolved question".to_string());
    }
    // Long, dense text is likely a real episode or fact, not a fragment.
    let length = text.chars().count();
    score += (length as f64 / 400.0).min(0.2);
    (unit(score), reasons)
}

/// Score how much attention a candidate deserves. All inputs are explicit so
/// the same call in a test always returns the same number.
pub fn attention_score(candidate: &MemoryCandidate, context: &AttentionContext) -> AttentionScore {
    let content = candidate.content.as_str();
    let novelty = unit(1.0 - context.max_similarity.clamp(0.0, 1.0));
    let goal_relevance = context
        .goal
        .as_deref()
        .map(|goal| overlap(goal, content))
        .unwrap_or(0.0)
        .max(
            context
                .active_context
                .iter()
                .map(|active| overlap(active, content))
                .fold(0.0, f64::max),
        );
    let source_trust = context.source_reliability.clamp(0.0, 1.0);
    let recurrence = (f64::from(context.recurrence) / 5.0).min(1.0);
    let (salience, salience_reasons) = salience_markers(content);

    let mut score = 0.38 * novelty
        + 0.24 * goal_relevance
        + 0.14 * source_trust
        + 0.14 * salience
        + 0.05 * recurrence
        + 0.05 * candidate.source.trust();
    if context.protected {
        score += 0.1;
    }
    if let Some(hint) = candidate.importance_hint {
        score = 0.75 * score + 0.25 * hint.clamp(0.0, 1.0);
    }
    let score = unit(score);

    let mut reasons = vec![
        format!(
            "novelty {novelty:.2} (best similarity {:.2})",
            context.max_similarity
        ),
        format!("goal relevance {goal_relevance:.2}"),
        format!("source trust {source_trust:.2} ({})", candidate.source),
        format!("recurrence {:.2} ({})", recurrence, context.recurrence),
    ];
    reasons.extend(salience_reasons);
    if context.protected {
        reasons.push("protected content".to_string());
    }

    AttentionScore {
        score,
        novelty,
        goal_relevance,
        source_trust,
        salience,
        recurrence,
        reasons,
    }
}

/// Build the final encoding plan. Duplicate and related ids are discovered by
/// the caller (which owns database access) and only recorded here.
pub fn encode_candidate(
    candidate: &MemoryCandidate,
    classification: Classification,
    attention: AttentionScore,
    duplicate_of: Option<String>,
    related_memory_ids: Vec<String>,
) -> EncodePlan {
    let normalized_content = normalize_content(&candidate.content);
    let key = content_key(&normalized_content);
    let verification = candidate.source.default_verification();
    let confidence = candidate.confidence.unwrap_or_else(|| {
        unit(
            0.25 + classification.confidence * 0.35
                + attention.score * 0.25
                + candidate.source.trust() * 0.15,
        )
    });
    let importance = candidate
        .importance_hint
        .unwrap_or(attention.score)
        .clamp(0.0, 1.0);

    let mut tags: Vec<String> = candidate
        .tags
        .iter()
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty())
        .collect();
    tags.sort();
    tags.dedup();

    let mut cue_anchors = candidate.cue_anchors.clone();
    if cue_anchors.is_empty() {
        // Named entities are the most useful deterministic anchors.
        cue_anchors.extend(candidate.entity_names.iter().cloned());
    }
    cue_anchors.sort();
    cue_anchors.dedup();

    let mut rationale = Vec::new();
    rationale.push(format!(
        "classified as {} (confidence {:.2})",
        classification.layer, classification.confidence
    ));
    rationale.extend(classification.reasons.iter().cloned());
    rationale.extend(attention.reasons.iter().cloned());
    if let Some(id) = &duplicate_of {
        rationale.push(format!("equivalent active memory exists: {id}"));
    }
    if !related_memory_ids.is_empty() {
        rationale.push(format!(
            "{} related memories found",
            related_memory_ids.len()
        ));
    }
    if let Some(note) = &candidate.rationale {
        rationale.push(note.clone());
    }

    EncodePlan {
        normalized_content,
        content_key: key,
        classification,
        attention,
        verification,
        confidence: unit(confidence),
        importance,
        tags,
        cue_anchors,
        duplicate_of,
        related_memory_ids,
        rationale,
    }
}

/// Split perceived text into bounded candidate segments.
///
/// Line and sentence boundaries are kept; bullet markers and surrounding
/// whitespace are removed. Repeated segments are dropped by identity key.
pub fn extract_candidates(content: &str, source: CandidateSource) -> Vec<MemoryCandidate> {
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in content.chars() {
        current.push(ch);
        if matches!(ch, '\n' | '.' | '!' | '?' | ';' | '。' | '！' | '？' | '؛') {
            segments.push(std::mem::take(&mut current));
        }
    }
    if !current.trim().is_empty() {
        segments.push(current);
    }

    let mut seen = std::collections::BTreeSet::new();
    let mut candidates = Vec::new();
    for segment in segments {
        let cleaned = segment
            .trim()
            .trim_start_matches(['-', '*', '•', '·', '–', '—'])
            .trim()
            .trim_end_matches(['.', '!', '?', ';', '。', '！', '？', '؛'])
            .trim()
            .to_string();
        if cleaned.chars().count() < 4 {
            continue;
        }
        if cleaned.chars().all(|c| !c.is_alphanumeric()) {
            continue;
        }
        if !seen.insert(content_key(&cleaned)) {
            continue;
        }
        candidates.push(MemoryCandidate::new(cleaned, source));
        if candidates.len() >= MAX_CANDIDATES_PER_OBSERVATION {
            break;
        }
    }
    candidates
}

/// Resolve known entities mentioned in `content`. Matching is exact over
/// normalized names and aliases: no guessed entity is invented.
pub fn extract_entities(content: &str, known: &[Entity]) -> Vec<String> {
    let haystack = format!(" {} ", crate::knowledge::fold_for_match(content));
    let mut found = Vec::new();
    for entity in known {
        let mut names = vec![entity.name.clone()];
        names.extend(entity.aliases.iter().cloned());
        for name in names {
            let needle = crate::knowledge::normalize_entity_name(&name);
            if needle.is_empty() {
                continue;
            }
            // ASCII names need a boundary so `art` does not match `start`.
            // Unsegmented scripts (Thai, CJK) have no spaces to rely on.
            let matched = if needle.is_ascii() {
                haystack.contains(&format!(" {needle} "))
            } else {
                haystack.contains(&needle)
            };
            if matched {
                found.push(entity.id.clone());
                break;
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Best lexical overlap of `content` against existing memories, used as the
/// novelty input before a full retrieval pass.
pub fn best_content_overlap(content: &str, memories: &[Memory]) -> f64 {
    memories
        .iter()
        .map(|memory| overlap(content, &memory.content))
        .fold(0.0, f64::max)
}

/// Current instant used when a caller does not pin one.
pub fn scoring_now() -> String {
    now_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_procedure_in_english_and_thai() {
        let english = classify_candidate("How to install the CLI: run cargo build", None);
        assert_eq!(english.layer, MemoryLayer::Procedural);
        let thai = classify_candidate("ขั้นตอนการติดตั้ง CLI", None);
        assert_eq!(thai.layer, MemoryLayer::Procedural);
    }

    #[test]
    fn classifies_episode_and_question() {
        let episode = classify_candidate("Yesterday we decided to ship 0.3.0", None);
        assert_eq!(episode.layer, MemoryLayer::Episodic);
        let question = classify_candidate("Open question: which index should we use?", None);
        assert_eq!(question.layer, MemoryLayer::Working);
    }

    #[test]
    fn hint_wins_and_is_explained() {
        let result = classify_candidate(
            "The capital of Thailand is Bangkok",
            Some(MemoryLayer::Episodic),
        );
        assert_eq!(result.layer, MemoryLayer::Episodic);
        assert!(result.reasons.iter().any(|reason| reason.contains("hint")));
        assert!(result.confidence > 0.0);
    }

    #[test]
    fn attention_rewards_novelty_and_goals() {
        let candidate =
            MemoryCandidate::new("Rust ownership model", CandidateSource::UserAssertion);
        let base = attention_score(&candidate, &AttentionContext::default());
        let focused = attention_score(
            &candidate,
            &AttentionContext {
                goal: Some("Rust ownership".to_string()),
                source_reliability: 0.9,
                ..AttentionContext::default()
            },
        );
        assert!(focused.score > base.score);
        assert!(focused.goal_relevance > 0.0);
    }

    #[test]
    fn extraction_is_bounded_deduplicated_and_keeps_thai() {
        let text = "- first useful fact\n- first useful fact\n- สิ่งที่ต้องจำ\n";
        let candidates = extract_candidates(text, CandidateSource::AgentObservation);
        assert_eq!(candidates.len(), 2);
        assert!(candidates.iter().any(|c| c.content.contains("สิ่งที่ต้องจำ")));
    }
}

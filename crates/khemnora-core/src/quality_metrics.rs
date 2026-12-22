//! Detection metrics for memory quality checks.
//!
//! Given labelled pairs and a [`QualityScanReport`], this reports true/false
//! positives and negatives per category instead of claiming accuracy from a
//! successful parse or a passing unit test. Pairs are unordered and the
//! scoring is deterministic.

use serde::{Deserialize, Serialize};

use crate::quality_review::{QualityIssueKind, QualityScanReport};

/// One labelled pair of memory ids that a detector should find.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelledPair {
    pub left: String,
    pub right: String,
    pub kind: QualityIssueKind,
}

/// Confusion counts and derived scores for one category.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectionScore {
    pub expected: usize,
    pub detected: usize,
    pub true_positives: usize,
    pub false_positives: usize,
    pub false_negatives: usize,
    pub precision: f64,
    pub recall: f64,
    pub f1: f64,
}

impl DetectionScore {
    pub fn empty() -> Self {
        Self {
            expected: 0,
            detected: 0,
            true_positives: 0,
            false_positives: 0,
            false_negatives: 0,
            precision: 1.0,
            recall: 1.0,
            f1: 1.0,
        }
    }
}

/// Per-category metrics for one scan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityMetricsReport {
    /// Exact/normalized/near duplicates scored as one family.
    pub duplicates: DetectionScore,
    pub contradictions: DetectionScore,
}

/// Unordered pair key.
pub fn pair_key(left: &str, right: &str) -> (String, String) {
    if left <= right {
        (left.to_string(), right.to_string())
    } else {
        (right.to_string(), left.to_string())
    }
}

/// Score detected pairs against labelled pairs.
///
/// Duplicate-family labels (`Duplicate` and `NearDuplicate`) are treated as
/// one category; `Contradiction` is scored separately. Other kinds are
/// ignored here.
pub fn evaluate_quality_metrics(
    report: &QualityScanReport,
    labels: &[LabelledPair],
) -> QualityMetricsReport {
    let expected_duplicates: Vec<(String, String)> = labels
        .iter()
        .filter(|label| is_duplicate_family(label.kind))
        .map(|label| pair_key(&label.left, &label.right))
        .collect();
    let expected_contradictions: Vec<(String, String)> = labels
        .iter()
        .filter(|label| label.kind == QualityIssueKind::Contradiction)
        .map(|label| pair_key(&label.left, &label.right))
        .collect();

    let detected_duplicates = duplicate_pairs(report);
    let detected_contradictions = contradiction_pairs(report);

    QualityMetricsReport {
        duplicates: score(&expected_duplicates, &detected_duplicates),
        contradictions: score(&expected_contradictions, &detected_contradictions),
    }
}

fn is_duplicate_family(kind: QualityIssueKind) -> bool {
    matches!(
        kind,
        QualityIssueKind::Duplicate | QualityIssueKind::NearDuplicate
    )
}

/// Every memory pair in a duplicate-family issue, deduplicated.
pub fn duplicate_pairs(report: &QualityScanReport) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for issue in &report.issues {
        if !is_duplicate_family(issue.kind) {
            continue;
        }
        for pair in issue.memory_ids.windows(2) {
            pairs.push(pair_key(&pair[0], &pair[1]));
        }
    }
    dedupe(pairs)
}

/// Every pair in a contradiction issue: memories when two exist, otherwise
/// the two claim ids.
pub fn contradiction_pairs(report: &QualityScanReport) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for issue in &report.issues {
        if issue.kind != QualityIssueKind::Contradiction {
            continue;
        }
        let ids = if issue.memory_ids.len() >= 2 {
            &issue.memory_ids
        } else {
            &issue.claim_ids
        };
        if ids.len() >= 2 {
            pairs.push(pair_key(&ids[0], &ids[1]));
        }
    }
    dedupe(pairs)
}

fn dedupe(mut pairs: Vec<(String, String)>) -> Vec<(String, String)> {
    pairs.sort();
    pairs.dedup();
    pairs
}

fn score(expected: &[(String, String)], detected: &[(String, String)]) -> DetectionScore {
    let expected_set: std::collections::BTreeSet<&(String, String)> = expected.iter().collect();
    let detected_set: std::collections::BTreeSet<&(String, String)> = detected.iter().collect();
    let true_positives = expected_set.intersection(&detected_set).count();
    let false_positives = detected_set.difference(&expected_set).count();
    let false_negatives = expected_set.difference(&detected_set).count();
    let precision = ratio(true_positives, true_positives + false_positives);
    let recall = ratio(true_positives, true_positives + false_negatives);
    let f1 = if precision + recall > 0.0 {
        2.0 * precision * recall / (precision + recall)
    } else {
        0.0
    };
    DetectionScore {
        expected: expected.len(),
        detected: detected.len(),
        true_positives,
        false_positives,
        false_negatives,
        precision,
        recall,
        f1,
    }
}

fn ratio(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        1.0
    } else {
        numerator as f64 / denominator as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: &str, b: &str) -> (String, String) {
        pair_key(a, b)
    }

    #[test]
    fn perfect_detection_scores_one() {
        let score = score(&[pair("a", "b")], &[pair("b", "a")]);
        assert_eq!(score.true_positives, 1);
        assert_eq!(score.precision, 1.0);
        assert_eq!(score.recall, 1.0);
        assert_eq!(score.f1, 1.0);
    }

    #[test]
    fn false_positives_and_negatives_are_reported() {
        let score = score(
            &[pair("a", "b"), pair("c", "d")],
            &[pair("a", "b"), pair("x", "y")],
        );
        assert_eq!(score.true_positives, 1);
        assert_eq!(score.false_positives, 1);
        assert_eq!(score.false_negatives, 1);
        assert_eq!(score.precision, 0.5);
        assert_eq!(score.recall, 0.5);
        assert!((score.f1 - 0.5).abs() < 1e-9);
    }

    #[test]
    fn empty_denominators_are_not_reported_as_failures() {
        let score = score(&[], &[]);
        assert_eq!(score.precision, 1.0);
        assert_eq!(score.recall, 1.0);
    }

    #[test]
    fn duplicate_family_includes_near_duplicates() {
        assert!(is_duplicate_family(QualityIssueKind::Duplicate));
        assert!(is_duplicate_family(QualityIssueKind::NearDuplicate));
        assert!(!is_duplicate_family(QualityIssueKind::Contradiction));
    }
}

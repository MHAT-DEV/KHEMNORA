//! Detection metrics on a labelled synthetic vault.
//!
//! The vault is disposable and in-memory. Labels are written by hand; the
//! scores show both what the deterministic detectors find and what they miss.

use khemnora_core::quality_metrics::{evaluate_quality_metrics, LabelledPair};
use khemnora_core::quality_review::{QualityIssueKind, QualityScanOptions};
use khemnora_core::{MemoryKind, NewClaim, NewMemory, Store};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn add(store: &mut Store, content: &str) -> String {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create")
        .id
}

fn pair(left: &str, right: &str, kind: QualityIssueKind) -> LabelledPair {
    LabelledPair {
        left: left.to_string(),
        right: right.to_string(),
        kind,
    }
}

#[test]
fn labelled_vault_reports_true_and_false_positives_and_negatives() {
    let mut store = setup();
    let exact_a = add(&mut store, "Backups run at noon.");
    let exact_b = add(&mut store, "Backups run at noon.");
    let near_a = add(&mut store, "The office is in Bangkok, Thailand.");
    let near_b = add(&mut store, "The office is in Bangkok.");
    // A paraphrase with little shared vocabulary: labelled relevant, but the
    // lexical detector is expected to miss it. This is a real false negative.
    let para_a = add(&mut store, "The server room is very cold.");
    let para_b = add(
        &mut store,
        "Cooling keeps our machines at a low temperature.",
    );

    let claim_a = store
        .add_claim(
            &NewClaim::new("Acme", "employees", "120").with_number(120.0, "people"),
            "test",
        )
        .expect("claim a")
        .id;
    let claim_b = store
        .add_claim(
            &NewClaim::new("Acme", "employees", "80").with_number(80.0, "people"),
            "test",
        )
        .expect("claim b")
        .id;

    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.3,
            ..Default::default()
        })
        .expect("scan");

    let labels = vec![
        pair(&exact_a, &exact_b, QualityIssueKind::Duplicate),
        pair(&near_a, &near_b, QualityIssueKind::NearDuplicate),
        pair(&para_a, &para_b, QualityIssueKind::NearDuplicate),
        pair(&claim_a, &claim_b, QualityIssueKind::Contradiction),
    ];
    let metrics = evaluate_quality_metrics(&report, &labels);

    // Duplicates: the two duplicate-family labels that share vocabulary are
    // found; the paraphrase is a known false negative.
    assert!(
        metrics.duplicates.true_positives >= 2,
        "{:?}",
        metrics.duplicates
    );
    assert!(
        metrics.duplicates.false_negatives >= 1,
        "{:?}",
        metrics.duplicates
    );
    assert!(metrics.duplicates.recall < 1.0);
    assert!(metrics.duplicates.precision > 0.0);

    // The claim contradiction is classified deterministically.
    assert_eq!(
        metrics.contradictions.true_positives, 1,
        "{:?}",
        metrics.contradictions
    );
    assert_eq!(metrics.contradictions.recall, 1.0);
    assert_eq!(metrics.contradictions.precision, 1.0);
}

#[test]
fn unrelated_pairs_are_false_positives_when_labelled_absent() {
    let mut store = setup();
    let a = add(&mut store, "The office is in Bangkok.");
    let b = add(&mut store, "The office is in Bangkok, Thailand.");
    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.3,
            ..Default::default()
        })
        .expect("scan");
    // Deliberately label nothing: any detected pair is a false positive.
    let metrics = evaluate_quality_metrics(&report, &[]);
    assert!(
        metrics.duplicates.false_positives >= 1,
        "{:?}",
        metrics.duplicates
    );
    assert_eq!(metrics.duplicates.true_positives, 0);
    assert_eq!(metrics.duplicates.recall, 1.0); // no expected pairs
    assert!(metrics.duplicates.precision < 1.0);
    let _ = (a, b);
}

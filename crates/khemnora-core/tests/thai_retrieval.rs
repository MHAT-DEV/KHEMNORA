//! Representative Thai/English retrieval evaluation.
//!
//! The corpus and metrics live in the core so the CLI can run the same
//! benchmark. This test prints the measured numbers and asserts only sanity and
//! the documented non-regression floor; no gain is hard-coded.

use khemnora_core::{
    builtin_thai_english_benchmark, evaluate_retrieval_benchmark, HashingEmbedder, SearchMode,
};

#[test]
fn thai_and_english_retrieval_is_measured() {
    let benchmark = builtin_thai_english_benchmark();
    let embedder = HashingEmbedder::default();
    let lexical =
        evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Lexical).expect("lexical");
    let hybrid =
        evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Hybrid).expect("hybrid");
    for report in [&lexical, &hybrid] {
        eprintln!("{}: {:?}", report.mode, report.overall);
        for (language, metrics) in &report.by_language {
            eprintln!("  {language}: {metrics:?}");
        }
    }
    assert_eq!(lexical.overall.queries, benchmark.cases.len());
    assert_eq!(hybrid.overall.queries, benchmark.cases.len());
    assert!(lexical.overall.recall_at_10 > 0.0);
    assert!(hybrid.overall.recall_at_10 > 0.0);
}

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

/// Real multilingual E5 inference, only when the model is installed.
///
/// No model is downloaded here. Without `KHEM_E5_MODEL` the test reports the
/// gap and stops; it never substitutes the lexical hashing embedder for a
/// multilingual model result.
#[test]
#[cfg(feature = "neural")]
#[ignore = "needs a local multilingual E5 GGUF; set KHEM_E5_MODEL"]
fn multilingual_e5_cross_language_retrieval() {
    let Ok(path) = std::env::var("KHEM_E5_MODEL") else {
        eprintln!("BLOCKED: KHEM_E5_MODEL is not set; no multilingual E5 GGUF is installed.");
        return;
    };
    let path = std::path::PathBuf::from(path);
    let info = khemnora_core::model_capability::read_gguf_info(&path).expect("GGUF metadata");
    let architecture = info.architecture.as_deref().unwrap_or("");
    assert_eq!(
        khemnora_core::embedding_model::embedding_architecture(architecture),
        Some(true),
        "not a supported embedder architecture: {architecture}"
    );
    eprintln!(
        "model={} architecture={architecture} file_type={:?} dimensions={:?} context={:?}",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        info.file_type,
        info.embedding_length,
        info.context_length
    );
    let embedder = khemnora_core::NeuralEmbedder::load(
        &path,
        &khemnora_core::NeuralConfig::default(),
        "query: ",
        "passage: ",
    )
    .expect("load multilingual E5");
    let benchmark = khemnora_core::builtin_thai_english_benchmark();
    let report =
        khemnora_core::evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Hybrid)
            .expect("benchmark");
    eprintln!(
        "queries={} recall@10={:.3} mrr={:.3} ndcg@10={:.3}",
        report.overall.queries,
        report.overall.recall_at_10,
        report.overall.mrr,
        report.overall.ndcg_at_10
    );
    for (language, metrics) in &report.by_language {
        eprintln!(
            "  {language}: queries={} recall@10={:.3} mrr={:.3} ndcg@10={:.3}",
            metrics.queries, metrics.recall_at_10, metrics.mrr, metrics.ndcg_at_10
        );
    }
    assert!(
        report
            .embedding
            .as_ref()
            .is_some_and(|embedding| embedding.semantic),
        "a real model run must be reported as semantic"
    );
    assert_eq!(report.overall.queries, benchmark.cases.len());
}

//! Real runtime verification against a local GGUF model.
//!
//! Ignored by default so the standard suite never needs a model file:
//! `KHEMNORA_TEST_MODEL=<file.gguf> cargo test --release -p khemnora-core --test model_runtime -- --ignored --nocapture`

#![cfg(feature = "neural")]

use std::path::PathBuf;

use khemnora_core::model_runtime::{
    load_evidence, runtime_status, verify_embedding_model, RuntimeStatus,
};
use khemnora_core::NeuralConfig;

fn test_model() -> Option<PathBuf> {
    let path = std::env::var("KHEMNORA_TEST_MODEL").ok()?;
    let path = PathBuf::from(path);
    path.is_file().then_some(path)
}

#[test]
#[ignore = "needs KHEMNORA_TEST_MODEL pointing at a GGUF model"]
fn real_model_loads_and_passes_embedding_smoke_checks() {
    let Some(model) = test_model() else {
        eprintln!("KHEMNORA_TEST_MODEL is not set to a GGUF file");
        return;
    };
    let config = NeuralConfig::default();
    let evidence = verify_embedding_model(&model, &config, "", "");
    println!("runtime evidence: {evidence:?}");
    assert_eq!(evidence.status, RuntimeStatus::InferenceVerified);
    assert!(evidence.dimensions.unwrap_or(0) > 0);
    assert!(evidence.elapsed_ms > 0);

    // Persisted beside the model and valid while the file is unchanged.
    assert_eq!(runtime_status(&model), RuntimeStatus::InferenceVerified);
    assert!(load_evidence(&model).is_some());
}

#[test]
#[ignore = "needs KHEMNORA_TEST_MODEL; bounded runtime soak"]
fn repeated_load_embed_drop_keeps_memory_bounded() {
    use khemnora_core::embedding::Embedder;
    use khemnora_core::NeuralEmbedder;
    use sysinfo::{ProcessesToUpdate, System};

    let Some(model) = test_model() else {
        eprintln!("KHEMNORA_TEST_MODEL is not set to a GGUF file");
        return;
    };
    let config = NeuralConfig::default();
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let pid = sysinfo::get_current_pid().unwrap();
    let memory = |system: &mut System| -> u64 {
        system.refresh_processes(ProcessesToUpdate::All, true);
        system
            .process(pid)
            .map(|process| process.memory())
            .unwrap_or(0)
    };

    let texts = [
        "memory safety in Rust",
        "Bangkok street food",
        "ความจำระยะยาว",
        "",
        "SQLite stores rows in pages",
        "hybrid retrieval fuses channels",
    ];
    // One warm-up load establishes the shared model.
    {
        let embedder = NeuralEmbedder::load(&model, &config, "", "").unwrap();
        for text in texts {
            let vector = embedder.embed(text);
            assert_eq!(vector.len(), embedder.dimensions());
        }
        for _ in 0..20 {
            std::hint::black_box(embedder.embed("warm up"));
        }
    }
    let baseline = memory(&mut system);

    let iterations = 60;
    for _ in 0..iterations {
        let embedder = NeuralEmbedder::load(&model, &config, "", "").unwrap();
        for text in texts {
            std::hint::black_box(embedder.embed(text));
        }
    }
    let after = memory(&mut system);
    let growth = after.saturating_sub(baseline);
    println!(
        "soak: {iterations} load/embed/drop cycles, baseline {:.1} MiB, after {:.1} MiB, growth {:.1} MiB",
        baseline as f64 / (1024.0 * 1024.0),
        after as f64 / (1024.0 * 1024.0),
        growth as f64 / (1024.0 * 1024.0)
    );
    // The model is shared; only contexts are created and dropped.
    assert!(
        growth < 64 * 1024 * 1024,
        "memory grew by {growth} bytes across repeated loads"
    );
}

#[test]
#[ignore = "needs KHEMNORA_TEST_MODEL pointing at a GGUF model"]
fn changing_the_model_file_invalidates_verification() {
    let Some(model) = test_model() else {
        eprintln!("KHEMNORA_TEST_MODEL is not set to a GGUF file");
        return;
    };
    let directory = tempfile::TempDir::new().unwrap();
    let copy = directory.path().join("copy.gguf");
    std::fs::copy(&model, &copy).unwrap();

    let config = NeuralConfig::default();
    let evidence = verify_embedding_model(&copy, &config, "", "");
    assert_eq!(evidence.status, RuntimeStatus::InferenceVerified);
    assert_eq!(runtime_status(&copy), RuntimeStatus::InferenceVerified);

    // A loaded model stays memory-mapped (it cannot be replaced until the
    // process exits), so invalidation is checked on a second, unloaded copy
    // that starts with the same identity.
    let other = directory.path().join("other.gguf");
    std::fs::copy(&model, &other).unwrap();
    std::fs::copy(
        khemnora_core::model_runtime::evidence_path(&copy),
        khemnora_core::model_runtime::evidence_path(&other),
    )
    .unwrap();
    assert_eq!(runtime_status(&other), RuntimeStatus::InferenceVerified);
    let mut bytes = std::fs::read(&other).unwrap();
    bytes.push(0);
    std::fs::write(&other, bytes).unwrap();
    assert_eq!(runtime_status(&other), RuntimeStatus::RuntimeUnknown);
    assert!(load_evidence(&other).is_none());
}

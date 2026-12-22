use khemnora_core::embedding::{
    cosine_similarity, decode_vector, encode_vector, CosineScorer, Embedder, HashingEmbedder,
};
#[cfg(feature = "neural")]
use khemnora_core::{NeuralConfig, NeuralEmbedder};

/// Optional real-model harness. Set `KHEMNORA_TEST_MODEL` to a GGUF file and
/// run with `cargo test -p khemnora-core --test embedding -- --ignored`.
#[cfg(feature = "neural")]
fn test_model() -> Option<(NeuralEmbedder, String, String)> {
    let path = std::env::var("KHEMNORA_TEST_MODEL").ok()?;
    let path = std::path::PathBuf::from(path);
    if !path.is_file() {
        return None;
    }
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let spec = khemnora_core::embedding_model::known_model(&stem);
    let query_prefix = spec.map(|spec| spec.query_prefix).unwrap_or("");
    let document_prefix = spec.map(|spec| spec.document_prefix).unwrap_or("");
    let embedder = NeuralEmbedder::load(
        &path,
        &NeuralConfig::default(),
        query_prefix,
        document_prefix,
    )
    .expect("load test model");
    Some((
        embedder,
        query_prefix.to_string(),
        document_prefix.to_string(),
    ))
}

#[test]
fn embedding_is_deterministic_and_normalized() {
    let embedder = HashingEmbedder::default();
    let a = embedder.embed("KHEMNORA stores knowledge");
    let b = embedder.embed("KHEMNORA stores knowledge");
    assert_eq!(a, b);
    assert_eq!(a.len(), embedder.dimensions());
    let norm: f32 = a.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-5, "expected unit norm, got {norm}");
}

#[test]
fn similar_text_scores_higher_than_unrelated() {
    let embedder = HashingEmbedder::default();
    let query = embedder.embed("Bangkok is the capital of Thailand");
    let related = embedder.embed("The capital of Thailand is Bangkok");
    let unrelated = embedder.embed("Rust ownership prevents data races");
    let related_score = cosine_similarity(&query, &related);
    let unrelated_score = cosine_similarity(&query, &unrelated);
    assert!(
        related_score > unrelated_score,
        "related {related_score} should beat unrelated {unrelated_score}"
    );
}

#[test]
fn thai_substring_overlap_works_without_word_spaces() {
    let embedder = HashingEmbedder::default();
    let query = embedder.embed("กรุงเทพ");
    let related = embedder.embed("เมืองหลวงของประเทศไทยคือกรุงเทพมหานคร");
    let unrelated = embedder.embed("Rust ownership prevents data races");
    let related_score = cosine_similarity(&query, &related);
    let unrelated_score = cosine_similarity(&query, &unrelated);
    assert!(
        related_score > unrelated_score,
        "Thai related {related_score} should beat unrelated {unrelated_score}"
    );
    assert!(related_score > 0.0);
}

#[test]
fn empty_text_embeds_to_zero_vector() {
    let embedder = HashingEmbedder::default();
    let vector = embedder.embed("   ");
    assert!(vector.iter().all(|v| *v == 0.0));
    let other = embedder.embed("something");
    assert_eq!(cosine_similarity(&vector, &other), 0.0);
}

#[test]
fn byte_scorer_matches_decoded_similarity_exactly() {
    let embedder = HashingEmbedder::default();
    let query = embedder.embed("hybrid retrieval fuses channels");
    let scorer = CosineScorer::new(&query);
    for text in [
        "hybrid retrieval fuses channels",
        "SQLite stores rows",
        "",
        "ภาษาไทยไม่มีช่องว่าง",
    ] {
        let candidate = embedder.embed(text);
        let bytes = encode_vector(&candidate);
        assert_eq!(
            scorer.similarity_le_bytes(&bytes).to_bits(),
            cosine_similarity(&query, &candidate).to_bits(),
            "fused scoring drifted for {text:?}"
        );
    }
    // A truncated or over-long blob is rejected instead of scored.
    let bytes = encode_vector(&embedder.embed("short"));
    assert_eq!(scorer.similarity_le_bytes(&bytes[..bytes.len() - 3]), 0.0);
}

#[test]
fn vector_encoding_roundtrip() {
    let vector = vec![0.25f32, -1.5, 3.0, 0.0];
    let bytes = encode_vector(&vector);
    assert_eq!(bytes.len(), vector.len() * 4);
    assert_eq!(decode_vector(&bytes), vector);
    // Trailing partial bytes are ignored.
    let mut padded = bytes.clone();
    padded.extend_from_slice(&[1, 2]);
    assert_eq!(decode_vector(&padded), vector);
}

#[cfg(feature = "neural")]
#[test]
#[ignore = "needs KHEMNORA_TEST_MODEL pointing at a GGUF model"]
fn neural_embedding_is_normalized_and_repeatable() {
    let Some((embedder, _, _)) = test_model() else {
        return;
    };
    let first = embedder.embed("KHEMNORA stores knowledge locally");
    let second = embedder.embed("KHEMNORA stores knowledge locally");
    assert_eq!(first.len(), embedder.dimensions());
    assert_eq!(first, second, "CPU inference should be deterministic");
    let norm: f32 = first.iter().map(|value| value * value).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-4, "expected unit norm, got {norm}");
}

#[cfg(feature = "neural")]
#[test]
#[ignore = "needs KHEMNORA_TEST_MODEL pointing at a GGUF model"]
fn neural_batch_matches_single_embeddings() {
    let Some((embedder, _, _)) = test_model() else {
        return;
    };
    let texts = [
        "Bangkok is the capital of Thailand",
        "Rust prevents data races",
    ];
    let batch = embedder.embed_batch(&texts);
    assert_eq!(batch.len(), texts.len());
    for (text, batched) in texts.iter().zip(batch) {
        let single = embedder.embed(text);
        let similarity = cosine_similarity(&single, &batched);
        assert!(
            similarity > 0.999,
            "batch and single embeddings differ: {similarity}"
        );
    }
}

#[cfg(feature = "neural")]
#[test]
#[ignore = "needs KHEMNORA_TEST_MODEL pointing at a GGUF model"]
fn neural_semantic_similarity_beats_unrelated_text() {
    let Some((embedder, _, _)) = test_model() else {
        return;
    };
    let query = embedder.embed_query("Which city is the capital of Thailand?");
    let related = embedder.embed("Bangkok is the capital city of Thailand");
    let unrelated = embedder.embed("Rust ownership prevents data races");
    let related_score = cosine_similarity(&query, &related);
    let unrelated_score = cosine_similarity(&query, &unrelated);
    assert!(
        related_score > unrelated_score,
        "related {related_score} should beat unrelated {unrelated_score}"
    );
}

#[cfg(feature = "neural")]
#[test]
#[ignore = "needs KHEMNORA_TEST_MODEL pointing at a GGUF model"]
fn neural_thai_and_mixed_text_is_safe() {
    let Some((embedder, _, _)) = test_model() else {
        return;
    };
    for text in [
        "กรุงเทพเป็นเมืองหลวงของประเทศไทย",
        "ใช้ SQLite เก็บความจำถาวร",
        "",
    ] {
        let vector = embedder.embed(text);
        assert_eq!(vector.len(), embedder.dimensions());
        assert!(vector.iter().all(|value| value.is_finite()));
    }
}

#[test]
fn cosine_similarity_edge_cases() {
    assert_eq!(cosine_similarity(&[], &[]), 0.0);
    assert_eq!(cosine_similarity(&[1.0], &[1.0, 2.0]), 0.0);
    assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 2.0]), 0.0);
    let value = cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]);
    assert!((value - 1.0).abs() < 1e-9);
}

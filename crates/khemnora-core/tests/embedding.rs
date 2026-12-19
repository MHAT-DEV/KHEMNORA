use khemnora_core::embedding::{
    cosine_similarity, decode_vector, encode_vector, Embedder, HashingEmbedder,
};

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

#[test]
fn cosine_similarity_edge_cases() {
    assert_eq!(cosine_similarity(&[], &[]), 0.0);
    assert_eq!(cosine_similarity(&[1.0], &[1.0, 2.0]), 0.0);
    assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 2.0]), 0.0);
    let value = cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]);
    assert!((value - 1.0).abs() < 1e-9);
}

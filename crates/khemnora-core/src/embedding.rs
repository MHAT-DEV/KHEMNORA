//! Local embedding support.
//!
//! KHEMNORA ships a deterministic, offline embedder based on feature hashing
//! over word tokens and character trigrams. It requires no model download and
//! no network access. The [`Embedder`] trait lets later phases plug in neural
//! or provider-backed embedders without changing the index or retrieval code.

use std::fmt::Debug;

/// Something that turns text into a fixed-dimension vector.
pub trait Embedder: Debug + Send + Sync {
    /// Stable identifier stored with each vector. Changing the model
    /// invalidates old vectors.
    fn model_id(&self) -> &str;

    fn dimensions(&self) -> usize;

    /// Embed text. Implementations should return an L2-normalized vector of
    /// exactly [`Embedder::dimensions`] elements.
    fn embed(&self, text: &str) -> Vec<f32>;
}

/// Deterministic hashing embedder: word tokens plus character trigrams are
/// hashed into a fixed number of dimensions with signed accumulation.
///
/// This is a lexical embedding, not a neural one. It gives robust
/// fuzzy/substring matching (including Thai, which has no word separators) and
/// works entirely offline.
#[derive(Debug, Clone)]
pub struct HashingEmbedder {
    dimensions: usize,
    model: String,
}

impl HashingEmbedder {
    pub fn new(dimensions: usize) -> Self {
        assert!(dimensions >= 16, "embedding dimensions must be >= 16");
        Self {
            dimensions,
            model: format!("khemnora-hash-v1-{dimensions}"),
        }
    }
}

impl Default for HashingEmbedder {
    fn default() -> Self {
        Self::new(256)
    }
}

impl Embedder for HashingEmbedder {
    fn model_id(&self) -> &str {
        &self.model
    }

    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        let dimensions = self.dimensions;
        let mut vector = vec![0f32; dimensions];
        let mut add = |feature: &str, weight: f32| {
            let hash = fnv1a(feature.as_bytes());
            let index = (hash % dimensions as u64) as usize;
            let sign = if (hash >> 63) & 1 == 0 { 1.0 } else { -1.0 };
            vector[index] += sign * weight;
        };

        for token in text
            .to_lowercase()
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        {
            if token.is_empty() {
                continue;
            }
            add(token, 1.0);
            let chars: Vec<char> = token.chars().collect();
            if chars.len() >= 3 {
                for window in chars.windows(3) {
                    let trigram: String = window.iter().collect();
                    add(&trigram, 0.4);
                }
            }
        }

        l2_normalize(&mut vector);
        vector
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// L2-normalize in place. A zero vector stays zero.
pub fn l2_normalize(vector: &mut [f32]) {
    let norm = vector
        .iter()
        .map(|v| f64::from(*v) * f64::from(*v))
        .sum::<f64>()
        .sqrt();
    if norm > f64::EPSILON {
        for value in vector.iter_mut() {
            *value = (*value as f64 / norm) as f32;
        }
    }
}

/// Cosine similarity for vectors of the same length. Returns 0 on mismatch.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut norm_a = 0.0f64;
    let mut norm_b = 0.0f64;
    for (x, y) in a.iter().zip(b) {
        dot += f64::from(*x) * f64::from(*y);
        norm_a += f64::from(*x) * f64::from(*x);
        norm_b += f64::from(*y) * f64::from(*y);
    }
    if norm_a <= f64::EPSILON || norm_b <= f64::EPSILON {
        return 0.0;
    }
    dot / (norm_a.sqrt() * norm_b.sqrt())
}

/// Encode a vector as little-endian f32 bytes for SQLite storage.
pub fn encode_vector(vector: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Decode a little-endian f32 vector. Trailing partial bytes are ignored.
pub fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    let mut vector = Vec::with_capacity(bytes.len() / 4);
    let mut offset = 0;
    while offset + 4 <= bytes.len() {
        vector.push(f32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]));
        offset += 4;
    }
    vector
}

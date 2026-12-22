//! Local embedding support.
//!
//! KHEMNORA ships two local providers behind one [`Embedder`] trait:
//!
//! - [`HashingEmbedder`]: deterministic feature hashing over word tokens and
//!   character trigrams. No model, no download, works for every script.
//! - `NeuralEmbedder` (feature `neural`): real transformer embeddings from a
//!   local GGUF model through llama.cpp. No network access at inference time.
//!
//! The trait is the provider seam: indexing, ANN and retrieval never care
//! which implementation produced a vector, only that `model_id` identifies it
//! and the vectors are L2-normalized.

use std::fmt::Debug;

/// Something that turns text into a fixed-dimension vector.
pub trait Embedder: Debug + Send + Sync {
    /// Stable identifier stored with each vector. Changing the model
    /// invalidates old vectors.
    fn model_id(&self) -> &str;

    fn dimensions(&self) -> usize;

    /// Embed a document for storage. Implementations should return an
    /// L2-normalized vector of exactly [`Embedder::dimensions`] elements.
    fn embed(&self, text: &str) -> Vec<f32>;

    /// Embed a search query. Defaults to [`Embedder::embed`]; asymmetric
    /// models (for example E5 and Nomic) override it to add their query
    /// instruction prefix.
    fn embed_query(&self, text: &str) -> Vec<f32> {
        self.embed(text)
    }

    /// Embed several documents. The default is a plain loop; providers with
    /// batching support override it.
    fn embed_batch(&self, texts: &[&str]) -> Vec<Vec<f32>> {
        texts.iter().map(|text| self.embed(text)).collect()
    }

    /// True for learned/neural providers. Diagnostics only.
    fn is_neural(&self) -> bool {
        false
    }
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

/// Cosine similarity for one fixed query against many candidates.
///
/// The query norm is computed once. Each candidate then accumulates only the
/// dot product and its own norm, in the same order as
/// [`cosine_similarity`], so the result is identical.
pub struct CosineScorer<'a> {
    query: &'a [f32],
    query_squared_norm: f64,
}

impl<'a> CosineScorer<'a> {
    pub fn new(query: &'a [f32]) -> Self {
        let query_squared_norm = query
            .iter()
            .map(|value| f64::from(*value) * f64::from(*value))
            .sum();
        Self {
            query,
            query_squared_norm,
        }
    }

    pub fn similarity(&self, candidate: &[f32]) -> f64 {
        if self.query.len() != candidate.len() || self.query.is_empty() {
            return 0.0;
        }
        let mut dot = 0.0f64;
        let mut candidate_squared_norm = 0.0f64;
        for (query, candidate) in self.query.iter().zip(candidate) {
            dot += f64::from(*query) * f64::from(*candidate);
            candidate_squared_norm += f64::from(*candidate) * f64::from(*candidate);
        }
        self.finish(dot, candidate_squared_norm)
    }

    /// Score a candidate stored as little-endian f32 bytes without decoding it
    /// into a temporary buffer. Trailing partial bytes are ignored, so a byte
    /// length that is not a whole number of query dimensions returns 0.
    ///
    /// The arithmetic is the same operations in the same order as decoding
    /// with [`decode_vector`] and calling [`Self::similarity`].
    // `as_chunks` needs a newer Rust than the declared 1.80 minimum.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    pub fn similarity_le_bytes(&self, candidate: &[u8]) -> f64 {
        if self.query.is_empty() || candidate.len() / 4 != self.query.len() {
            return 0.0;
        }
        let mut dot = 0.0f64;
        let mut candidate_squared_norm = 0.0f64;
        for (query, chunk) in self.query.iter().zip(candidate.chunks_exact(4)) {
            let candidate = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            dot += f64::from(*query) * f64::from(candidate);
            candidate_squared_norm += f64::from(candidate) * f64::from(candidate);
        }
        self.finish(dot, candidate_squared_norm)
    }

    fn finish(&self, dot: f64, candidate_squared_norm: f64) -> f64 {
        if self.query_squared_norm <= f64::EPSILON || candidate_squared_norm <= f64::EPSILON {
            return 0.0;
        }
        dot / (self.query_squared_norm.sqrt() * candidate_squared_norm.sqrt())
    }
}

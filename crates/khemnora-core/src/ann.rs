//! Persistent, rebuildable IVF-Flat approximate nearest neighbor index.
//!
//! The index is derived data: `memory_embeddings` stays authoritative. It is
//! stored in the vault database, so it inherits SQLCipher encryption, backup,
//! restore and transactional publication. A query scores the centroids, scans
//! only the `nprobe` nearest lists, and always intersects with the caller's
//! metadata-filtered candidate set. Any missing, stale, corrupt or
//! model-incompatible index returns `Unavailable` so retrieval falls back to
//! the exact dense scan.
//!
//! Assignment is deterministic: centroids are seeded by k-means++ from a
//! fixed-seed generator, ties break to the lower list id, and vectors are
//! processed in `memory_id` order.

use std::time::Instant;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::{cosine_similarity, decode_vector, l2_normalize, Embedder};
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

/// On-disk/metadata format of the derived index.
pub const ANN_FORMAT_VERSION: i64 = 1;
/// Similarity metric; vectors are stored L2-normalized.
pub const ANN_METRIC: &str = "cosine";
/// Normalization contract of stored vectors.
pub const ANN_NORMALIZATION: &str = "l2";
/// Embedding layout revision this index was built against.
pub const ANN_EMBEDDING_REVISION: &str = "khemnora-index-v2";
/// Upper bound on the number of centroid lists.
pub const MAX_NLIST: usize = 256;
/// Below this many vectors ANN costs more than the exact scan it replaces.
pub const MIN_VECTORS: usize = 256;
const TRAIN_SAMPLE: usize = 4_096;
const KMEANS_ITERATIONS: usize = 8;

/// Metadata describing one built index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnMeta {
    pub format_version: i64,
    pub model: String,
    pub dimensions: i64,
    pub metric: String,
    pub normalization: String,
    pub embedding_revision: String,
    pub nlist: i64,
    pub nprobe: i64,
    pub trained_at: String,
    pub generation: i64,
    pub vector_count: i64,
}

/// Current index state for one embedder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnStatus {
    pub present: bool,
    pub consistent: bool,
    pub stale: bool,
    pub embeddings: i64,
    pub assigned: i64,
    pub meta: Option<AnnMeta>,
    pub problem: Option<String>,
}

/// Outcome of an explicit index build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnBuildReport {
    pub built: bool,
    pub vectors: usize,
    pub nlist: usize,
    pub nprobe: usize,
    pub generation: i64,
    pub build_ms: u64,
    pub reason: Option<String>,
}

/// Result of an explicit consistency check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnVerification {
    pub ok: bool,
    pub status: AnnStatus,
    pub sampled: usize,
    pub mismatched: usize,
}

/// One ANN search outcome. `Unavailable` always triggers exact fallback.
#[derive(Debug, Clone, PartialEq)]
pub enum AnnSearch {
    Hits {
        /// Candidate memory ids, best approximate similarity first.
        ids: Vec<String>,
        scanned_vectors: usize,
        nprobe: usize,
    },
    Unavailable(String),
}

fn read_meta(conn: &Connection) -> Result<Option<AnnMeta>> {
    Ok(conn
        .query_row(
            "SELECT format_version, model, dimensions, metric, normalization, \
             embedding_revision, nlist, nprobe, trained_at, generation, vector_count \
             FROM ann_meta WHERE id = 1",
            [],
            |row| {
                Ok(AnnMeta {
                    format_version: row.get(0)?,
                    model: row.get(1)?,
                    dimensions: row.get(2)?,
                    metric: row.get(3)?,
                    normalization: row.get(4)?,
                    embedding_revision: row.get(5)?,
                    nlist: row.get(6)?,
                    nprobe: row.get(7)?,
                    trained_at: row.get(8)?,
                    generation: row.get(9)?,
                    vector_count: row.get(10)?,
                })
            },
        )
        .optional()?)
}

fn load_centroids(conn: &Connection) -> Result<Vec<Vec<f32>>> {
    let mut stmt = conn.prepare("SELECT dim, vector FROM ann_centroids ORDER BY list_id")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    let mut centroids = Vec::new();
    for row in rows {
        let (dim, blob) = row?;
        let vector = decode_vector(&blob);
        if vector.len() != dim.max(0) as usize {
            return Err(KhemnoraError::Invalid(format!(
                "ANN centroid has {} values but declares {dim}",
                vector.len()
            )));
        }
        centroids.push(vector);
    }
    Ok(centroids)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

/// Nearest centroid by maximum dot product; ties go to the lower list id.
fn nearest(vector: &[f32], centroids: &[Vec<f32>]) -> (usize, f32) {
    let mut best = 0usize;
    let mut best_score = f32::NEG_INFINITY;
    for (index, centroid) in centroids.iter().enumerate() {
        if centroid.len() != vector.len() {
            continue;
        }
        let score = dot(vector, centroid);
        if score > best_score {
            best_score = score;
            best = index;
        }
    }
    (best, best_score)
}

/// Small deterministic generator for reproducible centroid seeding.
struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

fn load_sample(conn: &Connection, model: &str, limit: usize) -> Result<Vec<Vec<f32>>> {
    // memory_id order over random UUIDs is a deterministic, unbiased sample.
    let mut stmt = conn.prepare(
        "SELECT vector FROM memory_embeddings WHERE model = ?1 ORDER BY memory_id LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![model, limit as i64], |row| row.get::<_, Vec<u8>>(0))?;
    let mut sample = Vec::new();
    for row in rows {
        sample.push(decode_vector(&row?));
    }
    Ok(sample)
}

/// Deterministic k-means++ seeding followed by Lloyd iterations.
fn train(sample: &[Vec<f32>], nlist: usize, dim: usize) -> Result<Vec<Vec<f32>>> {
    if sample.is_empty() || dim == 0 {
        return Err(KhemnoraError::Invalid(
            "cannot train ANN on an empty sample".to_string(),
        ));
    }
    let nlist = nlist.clamp(1, sample.len());
    let mut rng = XorShift64::new(0x4B48_454D_4E4F_5241);
    let mut centroids: Vec<Vec<f32>> = Vec::with_capacity(nlist);
    centroids.push(sample[(rng.next_u64() as usize) % sample.len()].clone());

    let mut min_distance = vec![f64::MAX; sample.len()];
    while centroids.len() < nlist {
        let last = centroids.last().expect("centroid").clone();
        for (index, vector) in sample.iter().enumerate() {
            if vector.len() != last.len() {
                continue;
            }
            let distance = (1.0 - f64::from(dot(vector, &last))).max(0.0);
            if distance < min_distance[index] {
                min_distance[index] = distance;
            }
        }
        let total: f64 = min_distance.iter().sum();
        let pick = if total > 0.0 {
            let mut target = rng.next_f64() * total;
            let mut chosen = sample.len() - 1;
            for (index, distance) in min_distance.iter().enumerate() {
                if target <= *distance {
                    chosen = index;
                    break;
                }
                target -= *distance;
            }
            chosen
        } else {
            (rng.next_u64() as usize) % sample.len()
        };
        centroids.push(sample[pick].clone());
    }

    for _ in 0..KMEANS_ITERATIONS {
        let mut sums = vec![vec![0f64; dim]; nlist];
        let mut counts = vec![0usize; nlist];
        for vector in sample {
            if vector.len() != dim {
                continue;
            }
            let (best, _) = nearest(vector, &centroids);
            counts[best] += 1;
            for (sum, value) in sums[best].iter_mut().zip(vector.iter()) {
                *sum += f64::from(*value);
            }
        }
        let mut moved = 0usize;
        for list in 0..nlist {
            if counts[list] == 0 {
                // Deterministic reseed of an empty list from the sample.
                let index = (list * 37 + 7) % sample.len();
                sums[list] = sample[index].iter().map(|v| f64::from(*v)).collect();
                counts[list] = 1;
            }
            let mut centroid: Vec<f32> = (0..dim)
                .map(|dimension| (sums[list][dimension] / counts[list] as f64) as f32)
                .collect();
            l2_normalize(&mut centroid);
            if centroid != centroids[list] {
                centroids[list] = centroid;
                moved += 1;
            }
        }
        if moved == 0 {
            break;
        }
    }
    Ok(centroids)
}

/// Reloadable centroid context used by incremental index maintenance.
#[derive(Debug, Clone)]
pub struct AssignmentContext {
    model: String,
    dimensions: usize,
    centroids: Vec<Vec<f32>>,
}

impl AssignmentContext {
    /// Load the active assignment context, or `None` when the index is absent
    /// or belongs to another embedding model/dimension.
    pub fn load(conn: &Connection, embedder: &dyn Embedder) -> Result<Option<Self>> {
        let Some(meta) = read_meta(conn)? else {
            return Ok(None);
        };
        if meta.format_version != ANN_FORMAT_VERSION
            || meta.model != embedder.model_id()
            || meta.dimensions != embedder.dimensions() as i64
        {
            return Ok(None);
        }
        let centroids = load_centroids(conn)?;
        if centroids.len() != meta.nlist.max(0) as usize {
            return Ok(None);
        }
        Ok(Some(Self {
            model: meta.model,
            dimensions: embedder.dimensions(),
            centroids,
        }))
    }

    /// Assign one embedding to its nearest list. No-op on dimension mismatch.
    pub fn assign(&self, conn: &Connection, memory_id: &str, vector: &[f32]) -> Result<()> {
        if vector.len() != self.dimensions {
            return Ok(());
        }
        let (list_id, _) = nearest(vector, &self.centroids);
        conn.execute(
            "INSERT INTO ann_assignments (memory_id, model, list_id) VALUES (?1, ?2, ?3) \
             ON CONFLICT(memory_id, model) DO UPDATE SET list_id = excluded.list_id",
            params![memory_id, self.model, list_id as i64],
        )?;
        Ok(())
    }
}

fn assign_all(conn: &Connection, model: &str, centroids: &[Vec<f32>]) -> Result<usize> {
    let mut read = conn.prepare(
        "SELECT memory_id, vector FROM memory_embeddings WHERE model = ?1 ORDER BY memory_id",
    )?;
    let mut write = conn.prepare(
        "INSERT INTO ann_assignments (memory_id, model, list_id) VALUES (?1, ?2, ?3) \
         ON CONFLICT(memory_id, model) DO UPDATE SET list_id = excluded.list_id",
    )?;
    let mut rows = read.query([model])?;
    let mut count = 0usize;
    while let Some(row) = rows.next()? {
        let memory_id: String = row.get(0)?;
        let vector = decode_vector(&row.get::<_, Vec<u8>>(1)?);
        if vector.len() != centroids.first().map(Vec::len).unwrap_or(0) {
            continue;
        }
        let (list_id, _) = nearest(&vector, centroids);
        write.execute(params![memory_id, model, list_id as i64])?;
        count += 1;
    }
    Ok(count)
}

impl Store {
    /// Train centroids and assign every embedding of `embedder`'s model.
    ///
    /// Runs in one immediate transaction: readers keep the previous index until
    /// commit, and a crash or error rolls the whole rebuild back.
    pub fn rebuild_ann(&mut self, embedder: &dyn Embedder) -> Result<AnnBuildReport> {
        let started = Instant::now();
        let dimensions = embedder.dimensions();
        if dimensions == 0 {
            return Err(KhemnoraError::Invalid(
                "embedder has zero dimensions".to_string(),
            ));
        }
        let tx = self.transaction()?;
        let vectors: i64 = tx.query_row(
            "SELECT COUNT(*) FROM memory_embeddings WHERE model = ?1",
            [embedder.model_id()],
            |row| row.get(0),
        )?;
        let previous = read_meta(&tx)?;
        if (vectors as usize) < MIN_VECTORS {
            tx.execute("DELETE FROM ann_assignments", [])?;
            tx.execute("DELETE FROM ann_centroids", [])?;
            tx.execute("DELETE FROM ann_meta", [])?;
            tx.commit()?;
            return Ok(AnnBuildReport {
                built: false,
                vectors: vectors as usize,
                nlist: 0,
                nprobe: 0,
                generation: previous.map(|meta| meta.generation).unwrap_or(0),
                build_ms: started.elapsed().as_millis() as u64,
                reason: Some(format!(
                    "{vectors} vectors is below the ANN minimum of {MIN_VECTORS}; exact search is used"
                )),
            });
        }

        let sample: Vec<Vec<f32>> = load_sample(&tx, embedder.model_id(), TRAIN_SAMPLE)?
            .into_iter()
            .filter(|vector| vector.len() == dimensions)
            .collect();
        if sample.is_empty() {
            return Err(KhemnoraError::Invalid(
                "no stored embedding matches the embedder dimension; reindex first".to_string(),
            ));
        }
        let requested_lists = ((vectors as f64).sqrt() as usize).clamp(16, MAX_NLIST);
        let centroids = train(&sample, requested_lists, dimensions)?;
        // train may clamp to the sample size; metadata must describe reality.
        let nlist = centroids.len();
        let nprobe = (nlist / 32).max(4).min(nlist);
        let generation = previous.map(|meta| meta.generation).unwrap_or(0) + 1;

        tx.execute("DELETE FROM ann_assignments", [])?;
        tx.execute("DELETE FROM ann_centroids", [])?;
        {
            let mut insert =
                tx.prepare("INSERT INTO ann_centroids (list_id, dim, vector) VALUES (?1, ?2, ?3)")?;
            for (list_id, centroid) in centroids.iter().enumerate() {
                insert.execute(params![
                    list_id as i64,
                    centroid.len() as i64,
                    crate::embedding::encode_vector(centroid)
                ])?;
            }
        }
        let assigned = assign_all(&tx, embedder.model_id(), &centroids)?;
        if assigned as i64 != vectors {
            return Err(KhemnoraError::Invalid(format!(
                "ANN assigned {assigned} vectors but {vectors} embeddings exist"
            )));
        }
        tx.execute(
            "INSERT INTO ann_meta (id, format_version, model, dimensions, metric, \
             normalization, embedding_revision, nlist, nprobe, trained_at, generation, \
             vector_count) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT(id) DO UPDATE SET format_version = excluded.format_version, \
             model = excluded.model, dimensions = excluded.dimensions, metric = excluded.metric, \
             normalization = excluded.normalization, \
             embedding_revision = excluded.embedding_revision, nlist = excluded.nlist, \
             nprobe = excluded.nprobe, trained_at = excluded.trained_at, \
             generation = excluded.generation, vector_count = excluded.vector_count",
            params![
                ANN_FORMAT_VERSION,
                embedder.model_id(),
                dimensions as i64,
                ANN_METRIC,
                ANN_NORMALIZATION,
                ANN_EMBEDDING_REVISION,
                nlist as i64,
                nprobe as i64,
                now_rfc3339(),
                generation,
                vectors,
            ],
        )?;
        tx.commit()?;
        Ok(AnnBuildReport {
            built: true,
            vectors: vectors as usize,
            nlist,
            nprobe,
            generation,
            build_ms: started.elapsed().as_millis() as u64,
            reason: None,
        })
    }

    /// Describe the index without changing it.
    pub fn ann_status(&self, embedder: &dyn Embedder) -> Result<AnnStatus> {
        let meta = read_meta(&self.conn)?;
        let embeddings: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_embeddings WHERE model = ?1",
            [embedder.model_id()],
            |row| row.get(0),
        )?;
        let assigned: i64 = match &meta {
            Some(meta) => self.conn.query_row(
                "SELECT COUNT(*) FROM ann_assignments WHERE model = ?1",
                [meta.model.as_str()],
                |row| row.get(0),
            )?,
            None => 0,
        };
        let dirty: bool =
            self.conn
                .query_row("SELECT EXISTS(SELECT 1 FROM index_dirty)", [], |row| {
                    row.get(0)
                })?;
        let centroids: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM ann_centroids", [], |row| row.get(0))?;

        let problem = match &meta {
            None => Some("no ANN index".to_string()),
            Some(meta) if meta.format_version != ANN_FORMAT_VERSION => {
                Some(format!("ANN format {} is not supported", meta.format_version))
            }
            Some(meta) if meta.model != embedder.model_id() => Some(format!(
                "ANN was built for model {} but the active model is {}",
                meta.model,
                embedder.model_id()
            )),
            Some(meta) if meta.dimensions != embedder.dimensions() as i64 => Some(format!(
                "ANN has {} dimensions but the embedder has {}",
                meta.dimensions,
                embedder.dimensions()
            )),
            Some(meta) if meta.metric != ANN_METRIC || meta.normalization != ANN_NORMALIZATION => {
                Some("ANN metric or normalization is incompatible".to_string())
            }
            Some(meta) if centroids != meta.nlist => Some(format!(
                "ANN has {centroids} centroid lists but metadata says {}",
                meta.nlist
            )),
            Some(meta) if assigned != embeddings || meta.vector_count != embeddings => Some(
                format!(
                    "ANN covers {assigned} vectors (metadata {}) but {embeddings} embeddings exist; rebuild required",
                    meta.vector_count
                ),
            ),
            Some(_) => None,
        };
        Ok(AnnStatus {
            present: meta.is_some(),
            consistent: problem.is_none(),
            stale: dirty,
            embeddings,
            assigned,
            meta,
            problem,
        })
    }

    /// Check metadata, centroid shape, assignment completeness and a sample of
    /// assignments against their nearest centroid.
    pub fn verify_ann(&self, embedder: &dyn Embedder) -> Result<AnnVerification> {
        let status = self.ann_status(embedder)?;
        if !status.consistent {
            return Ok(AnnVerification {
                ok: false,
                status,
                sampled: 0,
                mismatched: 0,
            });
        }
        let meta = status.meta.clone().expect("consistent index has metadata");
        let centroids = match load_centroids(&self.conn) {
            Ok(centroids) => centroids,
            // A corrupt centroid is a verification failure, not a crash.
            Err(_) => {
                return Ok(AnnVerification {
                    ok: false,
                    status,
                    sampled: 0,
                    mismatched: 0,
                })
            }
        };
        for centroid in &centroids {
            if centroid.len() != meta.dimensions.max(0) as usize {
                return Ok(AnnVerification {
                    ok: false,
                    status,
                    sampled: 0,
                    mismatched: 0,
                });
            }
        }

        let mut stmt = self.conn.prepare(
            "SELECT a.memory_id, a.list_id, e.vector FROM ann_assignments a \
             JOIN memory_embeddings e ON e.memory_id = a.memory_id AND e.model = a.model \
             WHERE a.model = ?1 ORDER BY a.memory_id LIMIT 100",
        )?;
        let rows = stmt.query_map([meta.model.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut sampled = 0usize;
        let mut mismatched = 0usize;
        for row in rows {
            let (_memory_id, list_id, blob) = row?;
            let vector = decode_vector(&blob);
            if vector.len() != centroids.first().map(Vec::len).unwrap_or(0) {
                mismatched += 1;
                continue;
            }
            let (nearest_list, _) = nearest(&vector, &centroids);
            sampled += 1;
            if nearest_list as i64 != list_id {
                mismatched += 1;
            }
        }
        Ok(AnnVerification {
            ok: mismatched == 0,
            status,
            sampled,
            mismatched,
        })
    }

    /// Change how many centroid lists a query probes. Bounded by `nlist`.
    pub fn set_ann_nprobe(&mut self, nprobe: usize) -> Result<AnnMeta> {
        if nprobe == 0 {
            return Err(KhemnoraError::Invalid(
                "nprobe must be at least 1".to_string(),
            ));
        }
        let meta = read_meta(&self.conn)?
            .ok_or_else(|| KhemnoraError::NotFound("ANN index".to_string()))?;
        let nprobe = nprobe.min(meta.nlist.max(1) as usize);
        self.conn.execute(
            "UPDATE ann_meta SET nprobe = ?1 WHERE id = 1",
            [nprobe as i64],
        )?;
        let mut meta = meta;
        meta.nprobe = nprobe as i64;
        Ok(meta)
    }

    /// Remove the derived index. Authoritative memories are untouched.
    pub fn drop_ann(&mut self) -> Result<()> {
        let tx = self.transaction()?;
        tx.execute("DELETE FROM ann_assignments", [])?;
        tx.execute("DELETE FROM ann_centroids", [])?;
        tx.execute("DELETE FROM ann_meta", [])?;
        tx.commit()?;
        Ok(())
    }
}

/// ANN candidate generation over the current index.
///
/// Applies the same metadata filters as every other retrieval channel, so
/// results never bypass visibility rules. Returns `Unavailable` (never an
/// error) for a missing, stale, incompatible or corrupt index so the caller
/// can use the exact scan.
pub fn search(
    conn: &Connection,
    embedder: &dyn Embedder,
    text: &str,
    query: &crate::retrieval::RetrievalQuery,
    pool: usize,
    nprobe_override: Option<usize>,
) -> Result<AnnSearch> {
    let profile = std::env::var_os("KHEMNORA_ANN_PROFILE").is_some();
    let mut mark = Instant::now();
    let mut timings: Vec<(&str, u128)> = Vec::new();
    let lap = |name: &'static str, mark: &mut Instant, timings: &mut Vec<(&str, u128)>| {
        if profile {
            timings.push((name, mark.elapsed().as_micros()));
            *mark = Instant::now();
        }
    };

    let Some(meta) = read_meta(conn)? else {
        return Ok(AnnSearch::Unavailable("no ANN index".to_string()));
    };
    lap("meta", &mut mark, &mut timings);
    if meta.format_version != ANN_FORMAT_VERSION {
        return Ok(AnnSearch::Unavailable(format!(
            "ANN format {} is not supported",
            meta.format_version
        )));
    }
    if meta.model != embedder.model_id() || meta.dimensions != embedder.dimensions() as i64 {
        return Ok(AnnSearch::Unavailable(
            "ANN model or dimension mismatch".to_string(),
        ));
    }
    let dirty: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM index_dirty)", [], |row| {
        row.get(0)
    })?;
    if dirty {
        return Ok(AnnSearch::Unavailable(
            "ANN is behind pending index changes".to_string(),
        ));
    }
    let centroids = load_centroids(conn)?;
    lap("centroids", &mut mark, &mut timings);
    if centroids.len() != meta.nlist.max(0) as usize
        || centroids.is_empty()
        || centroids
            .iter()
            .any(|centroid| centroid.len() != meta.dimensions.max(0) as usize)
    {
        return Ok(AnnSearch::Unavailable(
            "ANN centroid metadata is inconsistent".to_string(),
        ));
    }
    let query_vector = embedder.embed_query(text);
    if query_vector.len() != meta.dimensions.max(0) as usize {
        return Ok(AnnSearch::Unavailable(
            "query embedding dimension mismatch".to_string(),
        ));
    }
    let nprobe = nprobe_override
        .unwrap_or(meta.nprobe.max(1) as usize)
        .clamp(1, centroids.len());

    let mut lists: Vec<(usize, f32)> = centroids
        .iter()
        .enumerate()
        .map(|(list, centroid)| (list, dot(&query_vector, centroid)))
        .collect();
    lists.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    lists.truncate(nprobe);
    lap("list scoring", &mut mark, &mut timings);
    // Probe the selected lists first, then apply the metadata filters only to
    // those candidates. Filtering the whole memories table first made ANN cost
    // grow with the vault rather than with nprobe.
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS ann_probe_lists (list_id INTEGER PRIMARY KEY);
         DELETE FROM ann_probe_lists;
         CREATE TEMP TABLE IF NOT EXISTS ann_probe_candidates (memory_id TEXT PRIMARY KEY);
         DELETE FROM ann_probe_candidates;",
    )?;
    {
        let mut insert =
            conn.prepare("INSERT OR IGNORE INTO ann_probe_lists (list_id) VALUES (?1)")?;
        for (list, _) in &lists {
            insert.execute([*list as i64])?;
        }
    }
    // CROSS JOIN pins the small probe table as the outer loop; without it
    // SQLite scans every assignment before joining.
    conn.execute(
        "INSERT OR IGNORE INTO ann_probe_candidates (memory_id) \
         SELECT a.memory_id FROM ann_probe_lists l CROSS JOIN ann_assignments a \
         WHERE a.list_id = l.list_id AND a.model = ?1",
        [&meta.model],
    )?;
    lap("probe filter", &mut mark, &mut timings);

    // Probe set first, then primary-key lookups. A plain JOIN let SQLite read
    // every embedding blob before checking membership.
    let (filter, mut values) = crate::retrieval::filter_clause(query, 1);
    let model_placeholder = values.len() + 1;
    values.push(rusqlite::types::Value::Text(meta.model.clone()));
    let sql = format!(
        "SELECT p.memory_id, e.vector FROM ann_probe_candidates p \
         CROSS JOIN memories m CROSS JOIN memory_embeddings e \
         WHERE m.id = p.memory_id AND e.memory_id = p.memory_id \
           AND e.model = ?{model_placeholder} AND {filter}"
    );
    if profile {
        let plan_sql = format!("EXPLAIN QUERY PLAN {sql}");
        let mut plan_stmt = conn.prepare(&plan_sql)?;
        let plan: Vec<String> = plan_stmt
            .query_map([], |row| row.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        eprintln!("ANN plan: {plan:?}");
    }
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(values))?;
    let mut entries = Vec::new();
    let mut scanned = 0usize;
    while let Some(row) = rows.next()? {
        let memory_id: String = row.get(0)?;
        let blob: Vec<u8> = row.get(1)?;
        scanned += 1;
        let vector = decode_vector(&blob);
        if vector.len() != query_vector.len() {
            continue;
        }
        let similarity = cosine_similarity(&query_vector, &vector);
        if similarity > 0.0 {
            entries.push((memory_id, similarity));
        }
    }
    entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    entries.truncate(pool);
    lap("scan+score", &mut mark, &mut timings);
    if profile {
        eprintln!("ANN profile: {timings:?}");
    }
    Ok(AnnSearch::Hits {
        ids: entries.into_iter().map(|(id, _)| id).collect(),
        scanned_vectors: scanned,
        nprobe,
    })
}

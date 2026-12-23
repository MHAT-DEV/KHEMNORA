//! Incremental search index maintenance.
//!
//! The FTS table, the content-hash ledger and the embedding table are derived
//! data. They can always be rebuilt from `memories`.
//!
//! `index_dirty` is maintained by triggers in migration v5, so a pass reads
//! only memories that changed since the last pass. A no-op reindex is a single
//! indexed query instead of a whole-vault scan.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::db::{read_memory, Store};
use crate::embedding::{encode_vector, l2_normalize, Embedder};
use crate::error::{KhemnoraError, Result};
use crate::models::Memory;
use crate::now_rfc3339;

/// Bump when the indexed text layout changes so stale hashes invalidate.
pub(crate) const INDEX_FORMAT_VERSION: &str = "khemnora-index-v2";
const META_MODEL: &str = "active_model";
const META_FORMAT: &str = "index_format";
/// Documents embedded per inference call. Neural runtimes amortize better
/// over a small batch; hashing is unaffected.
const EMBED_BATCH: usize = 16;

/// Invalidate the derived index when the embedding model or index format
/// changed. Reads at most two metadata rows, so the no-op path stays O(1).
fn sync_index_settings(conn: &Connection, embedder: &dyn Embedder) -> Result<()> {
    let stored = |key: &str| -> Result<Option<String>> {
        Ok(conn
            .query_row(
                "SELECT value FROM index_meta WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?)
    };
    if stored(META_MODEL)?.as_deref() == Some(embedder.model_id())
        && stored(META_FORMAT)?.as_deref() == Some(INDEX_FORMAT_VERSION)
    {
        return Ok(());
    }
    conn.execute(
        "INSERT OR IGNORE INTO index_dirty (memory_id) SELECT id FROM memories",
        [],
    )?;
    for (key, value) in [
        (META_MODEL, embedder.model_id()),
        (META_FORMAT, INDEX_FORMAT_VERSION),
    ] {
        conn.execute(
            "INSERT INTO index_meta (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
    }
    Ok(())
}

/// Summary of one indexing pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IndexReport {
    /// Memories examined in this pass (the dirty set, not the whole vault).
    pub memories_scanned: usize,
    /// FTS rows inserted or replaced because the content hash changed.
    pub fts_updated: usize,
    /// Embedding rows inserted or replaced because the content hash changed.
    pub embeddings_updated: usize,
}

/// One stored embedding set: a model and the vectors produced by it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredEmbeddingModel {
    pub model: String,
    pub dimensions: i64,
    pub vectors: i64,
    pub updated_at: Option<String>,
}

/// Embedding health for the active provider.
///
/// `pending` counts memories whose vector for the active model is missing or
/// stale. It is the work a reindex would do, even after a crash or a model
/// switch; the index transaction makes that work resumable and idempotent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingStatus {
    pub provider: String,
    pub model: String,
    pub dimensions: usize,
    /// Model recorded as active by the last indexing pass.
    pub active_model: Option<String>,
    /// The active provider differs from the recorded one: a reindex is due.
    pub model_changed: bool,
    pub memories: i64,
    pub embedded: i64,
    pub pending: i64,
    /// Rows waiting in the incremental dirty set.
    pub dirty: i64,
    /// Every model with stored vectors, including inactive ones.
    pub stored_models: Vec<StoredEmbeddingModel>,
}

impl Store {
    /// Incrementally synchronize FTS5 and local embeddings with authoritative
    /// memories. Only memories whose content hash changed are re-indexed.
    pub fn reindex(&mut self, embedder: &dyn Embedder) -> Result<IndexReport> {
        // The common case after any search is "nothing changed". Return before
        // opening a transaction at all, so a search on a large vault pays only
        // three indexed reads, not a write-lock round trip.
        if index_is_current(&self.conn, embedder)? {
            return Ok(IndexReport::default());
        }
        let tx = self.conn.transaction()?;
        sync_index_settings(&tx, embedder)?;
        let report = index_all(&tx, embedder)?;
        tx.commit()?;
        Ok(report)
    }

    /// Drop the active model's derived search data and rebuild it from
    /// authoritative memories. Vectors from other models are kept: they are
    /// the rollback path when a new model disappoints.
    pub fn rebuild_index(&mut self, embedder: &dyn Embedder) -> Result<IndexReport> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM memory_fts", [])?;
        tx.execute("DELETE FROM search_index", [])?;
        tx.execute(
            "DELETE FROM memory_embeddings WHERE model = ?1",
            [embedder.model_id()],
        )?;
        tx.execute("DELETE FROM index_dirty", [])?;
        tx.execute(
            "INSERT INTO index_dirty (memory_id) SELECT id FROM memories",
            [],
        )?;
        sync_index_settings(&tx, embedder)?;
        let report = index_all(&tx, embedder)?;
        tx.commit()?;
        Ok(report)
    }

    /// Embedding health for `embedder`, derived from stored state only.
    pub fn embedding_status(&self, embedder: &dyn Embedder) -> Result<EmbeddingStatus> {
        let active_model: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM index_meta WHERE key = ?1",
                [META_MODEL],
                |row| row.get(0),
            )
            .optional()?;
        let memories: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))?;
        let embedded: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_embeddings WHERE model = ?1",
            [embedder.model_id()],
            |row| row.get(0),
        )?;
        let pending: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memories m WHERE NOT EXISTS ( \
                 SELECT 1 FROM memory_embeddings e \
                 JOIN search_index s ON s.memory_id = e.memory_id \
                 WHERE e.memory_id = m.id AND e.model = ?1 \
                   AND e.content_hash = s.content_hash)",
            [embedder.model_id()],
            |row| row.get(0),
        )?;
        let dirty: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM index_dirty", [], |row| row.get(0))?;
        let mut stmt = self.conn.prepare(
            "SELECT model, MAX(dim), COUNT(*), MAX(updated_at) \
             FROM memory_embeddings GROUP BY model ORDER BY model",
        )?;
        let stored_models = stmt
            .query_map([], |row| {
                Ok(StoredEmbeddingModel {
                    model: row.get(0)?,
                    dimensions: row.get(1)?,
                    vectors: row.get(2)?,
                    updated_at: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(EmbeddingStatus {
            provider: if embedder.is_neural() {
                "neural".to_string()
            } else {
                "hashing".to_string()
            },
            model: embedder.model_id().to_string(),
            dimensions: embedder.dimensions(),
            model_changed: active_model.as_deref() != Some(embedder.model_id()),
            active_model,
            memories,
            embedded,
            pending,
            dirty,
            stored_models,
        })
    }

    /// Remove vectors from every model except `keep`. Explicit and reversible
    /// only through backup; callers must confirm first.
    pub fn prune_embeddings(&mut self, keep: &str) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let removed = tx.execute("DELETE FROM memory_embeddings WHERE model != ?1", [keep])?;
        // The ANN index belongs to one model. If its vectors were pruned the
        // centroids are meaningless, so drop the derived index instead of
        // leaving a corrupt one behind.
        let ann_model: Option<String> = tx
            .query_row("SELECT model FROM ann_meta WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?;
        if ann_model.as_deref() != Some(keep) {
            tx.execute("DELETE FROM ann_meta", [])?;
        }
        tx.commit()?;
        Ok(removed)
    }
}

/// True when the dirty set is empty and the stored embedding model and index
/// format match, so a pass would do no work.
fn index_is_current(conn: &Connection, embedder: &dyn Embedder) -> Result<bool> {
    let stored = |key: &str| -> Result<Option<String>> {
        Ok(conn
            .query_row(
                "SELECT value FROM index_meta WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?)
    };
    if stored(META_MODEL)?.as_deref() != Some(embedder.model_id())
        || stored(META_FORMAT)?.as_deref() != Some(INDEX_FORMAT_VERSION)
    {
        return Ok(false);
    }
    let dirty: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM index_dirty)", [], |row| {
        row.get(0)
    })?;
    Ok(!dirty)
}

/// One indexing pass over every memory (archived included) inside `conn`'s
/// transaction. Returns how much derived data changed.
fn index_all(conn: &Connection, embedder: &dyn Embedder) -> Result<IndexReport> {
    // FTS5 `memory_id` is UNINDEXED, so deleting one memory at a time scans the
    // whole FTS table. Collect changed and removed rows and replace them with
    // one set-based delete and insert at the end.
    conn.execute(
        "CREATE TEMP TABLE IF NOT EXISTS reindex_fts_pending (
            memory_id   TEXT PRIMARY KEY,
            content     TEXT NOT NULL,
            abstraction TEXT NOT NULL,
            tags        TEXT NOT NULL
        )",
        [],
    )?;
    conn.execute("DELETE FROM reindex_fts_pending", [])?;
    conn.execute(
        "CREATE TEMP TABLE IF NOT EXISTS reindex_fts_removed (memory_id TEXT PRIMARY KEY)",
        [],
    )?;
    conn.execute("DELETE FROM reindex_fts_removed", [])?;

    let dirty: Vec<String> = {
        let mut stmt = conn.prepare("SELECT memory_id FROM index_dirty ORDER BY memory_id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut report = IndexReport::default();
    let model = embedder.model_id();
    let now = now_rfc3339();
    // Loaded once per pass; incremental assignment must not re-read centroids
    // for every changed memory.
    let ann = crate::ann::AssignmentContext::load(conn, embedder)?;
    let mut pending: Vec<PendingEmbedding> = Vec::with_capacity(EMBED_BATCH);

    for id in dirty {
        report.memories_scanned += 1;
        let Some(memory) = read_memory(conn, &id)? else {
            // Deleted memory: derived rows (except FTS) cascade; FTS is batched.
            conn.execute(
                "INSERT OR IGNORE INTO reindex_fts_removed (memory_id) VALUES (?1)",
                [&id],
            )?;
            conn.execute("DELETE FROM index_dirty WHERE memory_id = ?1", [&id])?;
            continue;
        };
        let content_hash = memory_content_hash(&memory);

        let indexed_hash: Option<String> = conn
            .query_row(
                "SELECT content_hash FROM search_index WHERE memory_id = ?1",
                [memory.id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if indexed_hash.as_deref() != Some(content_hash.as_str()) {
            // FTS is derived data: unsegmented runs are bigram-expanded so
            // Thai, Chinese, Japanese and Korean match substrings. The memory
            // itself keeps the original text untouched.
            let content = crate::text::segment_for_fts(&memory.content);
            let abstraction =
                crate::text::segment_for_fts(memory.abstraction.as_deref().unwrap_or(""));
            let tags = crate::text::segment_for_fts(&memory.tags.join(" "));
            conn.execute(
                "INSERT OR REPLACE INTO reindex_fts_pending \
                     (memory_id, content, abstraction, tags) VALUES (?1, ?2, ?3, ?4)",
                params![memory.id, content, abstraction, tags],
            )?;
            conn.execute(
                "INSERT INTO search_index (memory_id, content_hash, indexed_at) \
                 VALUES (?1, ?2, ?3) \
                 ON CONFLICT(memory_id) DO UPDATE SET \
                     content_hash = excluded.content_hash, \
                     indexed_at = excluded.indexed_at",
                params![memory.id, content_hash, now],
            )?;
            report.fts_updated += 1;
        }

        let embedded_hash: Option<String> = conn
            .query_row(
                "SELECT content_hash FROM memory_embeddings WHERE memory_id = ?1 AND model = ?2",
                params![memory.id, model],
                |row| row.get(0),
            )
            .optional()?;
        if embedded_hash.as_deref() != Some(content_hash.as_str()) {
            pending.push(PendingEmbedding {
                memory_id: memory.id.clone(),
                content_hash,
                text: embedding_text(&memory),
            });
            if pending.len() >= EMBED_BATCH {
                flush_embeddings(
                    conn,
                    embedder,
                    ann.as_ref(),
                    model,
                    &now,
                    &mut pending,
                    &mut report,
                )?;
            }
            // `flush_embeddings` clears the dirty rows it handles.
            continue;
        }
        conn.execute("DELETE FROM index_dirty WHERE memory_id = ?1", [&memory.id])?;
    }
    flush_embeddings(
        conn,
        embedder,
        ann.as_ref(),
        model,
        &now,
        &mut pending,
        &mut report,
    )?;
    if ann.is_some() {
        // Deletes cascade assignments; keep the metadata count in step.
        conn.execute(
            "UPDATE ann_meta SET vector_count = \
             (SELECT COUNT(*) FROM memory_embeddings WHERE model = ?1) \
             WHERE id = 1 AND model = ?1",
            [model],
        )?;
    }

    conn.execute(
        "DELETE FROM memory_fts WHERE memory_id IN (SELECT memory_id FROM reindex_fts_removed)",
        [],
    )?;
    conn.execute(
        "DELETE FROM memory_fts WHERE memory_id IN (SELECT memory_id FROM reindex_fts_pending)",
        [],
    )?;
    conn.execute(
        "INSERT INTO memory_fts (memory_id, content, abstraction, tags) \
         SELECT memory_id, content, abstraction, tags FROM reindex_fts_pending",
        [],
    )?;
    conn.execute("DELETE FROM reindex_fts_pending", [])?;
    conn.execute("DELETE FROM reindex_fts_removed", [])?;

    Ok(report)
}

/// One memory waiting for its embedding row.
struct PendingEmbedding {
    memory_id: String,
    content_hash: String,
    text: String,
}

/// Embed a batch, persist the vectors and clear their dirty rows.
///
/// Runs inside the caller's transaction: a failure rolls the whole pass back,
/// so an interrupted job leaves no half-embedded state behind.
fn flush_embeddings(
    conn: &Connection,
    embedder: &dyn Embedder,
    ann: Option<&crate::ann::AssignmentContext>,
    model: &str,
    now: &str,
    pending: &mut Vec<PendingEmbedding>,
    report: &mut IndexReport,
) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let texts: Vec<&str> = pending.iter().map(|item| item.text.as_str()).collect();
    let vectors = embedder.embed_batch(&texts);
    if vectors.len() != pending.len() {
        return Err(KhemnoraError::Invalid(format!(
            "embedder returned {} vectors for {} documents",
            vectors.len(),
            pending.len()
        )));
    }
    for (item, mut vector) in pending.drain(..).zip(vectors) {
        if vector.len() != embedder.dimensions() {
            return Err(KhemnoraError::Invalid(format!(
                "embedder returned {} dimensions, expected {}",
                vector.len(),
                embedder.dimensions()
            )));
        }
        // The trait contract says normalized; enforce it so stored vectors
        // always satisfy the cosine/ANN invariants.
        l2_normalize(&mut vector);
        let bytes = encode_vector(&vector);
        conn.execute(
            "INSERT INTO memory_embeddings \
                 (memory_id, model, dim, vector, content_hash, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(memory_id, model) DO UPDATE SET \
                 dim = excluded.dim, \
                 vector = excluded.vector, \
                 content_hash = excluded.content_hash, \
                 updated_at = excluded.updated_at",
            params![
                item.memory_id,
                model,
                embedder.dimensions() as i64,
                bytes,
                item.content_hash,
                now,
            ],
        )?;
        // The embedding row must exist first: the assignment has a
        // composite foreign key to it.
        if let Some(context) = ann {
            context.assign(conn, &item.memory_id, &vector)?;
        }
        conn.execute(
            "DELETE FROM index_dirty WHERE memory_id = ?1",
            [&item.memory_id],
        )?;
        report.embeddings_updated += 1;
    }
    Ok(())
}

/// Stable digest of everything this module indexes for one memory: kind,
/// content, abstraction, tags and cue anchors.
fn memory_content_hash(memory: &Memory) -> String {
    let mut hasher = Sha256::new();
    hasher.update(INDEX_FORMAT_VERSION.as_bytes());
    hasher.update([0u8]);
    hasher.update(memory.kind.as_str().as_bytes());
    hasher.update([0u8]);
    hasher.update(memory.content.as_bytes());
    hasher.update([0u8]);
    hasher.update(memory.abstraction.as_deref().unwrap_or("").as_bytes());
    hasher.update([0u8]);
    for tag in &memory.tags {
        hasher.update(tag.as_bytes());
        hasher.update([0u8]);
    }
    hasher.update([1u8]);
    for anchor in &memory.cue_anchors {
        hasher.update(anchor.as_bytes());
        hasher.update([0u8]);
    }
    hex::encode(hasher.finalize())
}

/// Text handed to the embedder. Includes every field covered by the hash.
fn embedding_text(memory: &Memory) -> String {
    let mut text = String::new();
    push_field(&mut text, memory.kind.as_str());
    push_field(&mut text, &memory.content);
    if let Some(abstraction) = &memory.abstraction {
        push_field(&mut text, abstraction);
    }
    if !memory.tags.is_empty() {
        push_field(&mut text, &memory.tags.join(" "));
    }
    if !memory.cue_anchors.is_empty() {
        push_field(&mut text, &memory.cue_anchors.join(" "));
    }
    text
}

fn push_field(text: &mut String, field: &str) {
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(field);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::{Embedder, HashingEmbedder};
    use crate::models::{MemoryKind, MemoryPatch, NewMemory};

    fn store() -> Store {
        let mut store = Store::open_in_memory().expect("in-memory store");
        store.migrate().expect("migrate");
        store
    }

    fn create(store: &mut Store, content: &str) -> Memory {
        store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
            .expect("create memory")
    }

    fn count(store: &Store, table: &str) -> i64 {
        store
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("count rows")
    }

    fn fts_rows(store: &Store) -> Vec<(String, String, String, String)> {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT memory_id, content, abstraction, tags FROM memory_fts \
                 ORDER BY memory_id",
            )
            .expect("prepare fts rows");
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .expect("query fts rows");
        rows.map(|row| row.expect("fts row")).collect()
    }

    fn embedding_rows(store: &Store) -> Vec<(String, String, i64, Vec<u8>, String)> {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT memory_id, model, dim, vector, content_hash \
                 FROM memory_embeddings ORDER BY memory_id, model",
            )
            .expect("prepare embedding rows");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .expect("query embedding rows");
        rows.map(|row| row.expect("embedding row")).collect()
    }

    #[test]
    fn empty_vault_indexes_to_zero() {
        let mut store = store();
        let embedder = HashingEmbedder::default();
        assert_eq!(store.reindex(&embedder).unwrap(), IndexReport::default());
        assert_eq!(
            store.rebuild_index(&embedder).unwrap(),
            IndexReport::default()
        );
    }

    #[test]
    fn first_index_populates_and_second_is_noop() {
        let mut store = store();
        create(&mut store, "Rust ownership prevents data races");
        create(&mut store, "ความจำถาวร persists across sessions");
        create(&mut store, "SQLite FTS5 powers full-text search");

        let embedder = HashingEmbedder::default();
        let first = store.reindex(&embedder).unwrap();
        assert_eq!(
            first,
            IndexReport {
                memories_scanned: 3,
                fts_updated: 3,
                embeddings_updated: 3,
            }
        );
        assert_eq!(count(&store, "memory_fts"), 3);
        assert_eq!(count(&store, "search_index"), 3);
        assert_eq!(count(&store, "memory_embeddings"), 3);

        let second = store.reindex(&embedder).unwrap();
        assert_eq!(
            second,
            IndexReport {
                memories_scanned: 0,
                fts_updated: 0,
                embeddings_updated: 0,
            }
        );
        assert_eq!(count(&store, "memory_fts"), 3);
        assert_eq!(count(&store, "memory_embeddings"), 3);
    }

    #[test]
    fn updating_content_reindexes_only_that_memory() {
        let mut store = store();
        let changed = create(&mut store, "original content");
        let untouched = create(&mut store, "other content");
        let embedder = HashingEmbedder::default();
        store.reindex(&embedder).unwrap();

        let patch = MemoryPatch {
            content: Some("revised content".to_string()),
            ..Default::default()
        };
        store.update_memory(&changed.id, &patch, "test").unwrap();

        let report = store.reindex(&embedder).unwrap();
        assert_eq!(
            report,
            IndexReport {
                memories_scanned: 1,
                fts_updated: 1,
                embeddings_updated: 1,
            }
        );

        let changed_content: String = store
            .conn
            .query_row(
                "SELECT content FROM memory_fts WHERE memory_id = ?1",
                [changed.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(changed_content, "revised content");
        let untouched_content: String = store
            .conn
            .query_row(
                "SELECT content FROM memory_fts WHERE memory_id = ?1",
                [untouched.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(untouched_content, "other content");
    }

    #[test]
    fn deleting_a_memory_drops_its_fts_row() {
        let mut store = store();
        let keep = create(&mut store, "keep me");
        let drop = create(&mut store, "delete me");
        let embedder = HashingEmbedder::default();
        store.reindex(&embedder).unwrap();
        assert_eq!(count(&store, "memory_fts"), 2);

        assert!(store.delete_memory(&drop.id, "test").unwrap());
        // FTS is not protected by foreign keys, so delete_memory removes its
        // rows explicitly in the same transaction.
        assert_eq!(count(&store, "memory_fts"), 1);

        let report = store.reindex(&embedder).unwrap();
        assert_eq!(
            report,
            IndexReport {
                memories_scanned: 1,
                fts_updated: 0,
                embeddings_updated: 0,
            }
        );
        assert_eq!(count(&store, "memory_fts"), 1);
        assert_eq!(count(&store, "search_index"), 1);
        assert_eq!(count(&store, "memory_embeddings"), 1);
        let ids: Vec<String> = fts_rows(&store).into_iter().map(|row| row.0).collect();
        assert_eq!(ids, vec![keep.id]);
    }

    #[test]
    fn rebuild_restores_wiped_index_identically() {
        let mut store = store();
        let mut tagged = NewMemory::new(MemoryKind::Project, "tagged memory");
        tagged.tags = vec!["alpha".into(), "beta".into()];
        tagged.abstraction = Some("short summary".into());
        tagged.cue_anchors = vec!["cue one".into(), "cue two".into()];
        store.create_memory(&tagged, "test").unwrap();
        create(&mut store, "plain memory");

        let embedder = HashingEmbedder::default();
        store.reindex(&embedder).unwrap();
        let fts_before = fts_rows(&store);
        let embeddings_before = embedding_rows(&store);

        store
            .conn
            .execute_batch(
                "DELETE FROM memory_fts;\
                 DELETE FROM search_index;\
                 DELETE FROM memory_embeddings;",
            )
            .unwrap();
        assert_eq!(count(&store, "memory_fts"), 0);

        let report = store.rebuild_index(&embedder).unwrap();
        assert_eq!(
            report,
            IndexReport {
                memories_scanned: 2,
                fts_updated: 2,
                embeddings_updated: 2,
            }
        );
        assert_eq!(fts_rows(&store), fts_before);
        assert_eq!(embedding_rows(&store), embeddings_before);

        // And the rebuilt index is immediately incremental again.
        assert_eq!(
            store.reindex(&embedder).unwrap(),
            IndexReport {
                memories_scanned: 0,
                fts_updated: 0,
                embeddings_updated: 0,
            }
        );
    }

    #[test]
    fn archived_memories_stay_indexed() {
        let mut store = store();
        let archived_before = create(&mut store, "archived before indexing");
        store.archive_memory(&archived_before.id, "test").unwrap();
        let archived_after = create(&mut store, "archived after indexing");
        let embedder = HashingEmbedder::default();

        let first = store.reindex(&embedder).unwrap();
        assert_eq!(first.memories_scanned, 2);

        // Archiving changes timestamps, not indexed text: no reindex needed.
        store.archive_memory(&archived_after.id, "test").unwrap();
        let second = store.reindex(&embedder).unwrap();
        assert_eq!(second.fts_updated, 0);
        assert_eq!(second.embeddings_updated, 0);

        let ids: Vec<String> = fts_rows(&store).into_iter().map(|row| row.0).collect();
        assert!(ids.contains(&archived_before.id));
        assert!(ids.contains(&archived_after.id));
    }

    #[test]
    fn changing_model_keeps_old_rows_and_indexes_active_model() {
        let mut store = store();
        create(&mut store, "first memory");
        create(&mut store, "second memory");

        let small = HashingEmbedder::new(128);
        let default = HashingEmbedder::default();
        store.reindex(&default).unwrap();
        assert_eq!(count(&store, "memory_embeddings"), 2);

        let report = store.reindex(&small).unwrap();
        assert_eq!(report.fts_updated, 0);
        assert_eq!(report.embeddings_updated, 2);
        assert_eq!(count(&store, "memory_embeddings"), 4);

        assert_eq!(
            store.reindex(&small).unwrap(),
            IndexReport {
                memories_scanned: 0,
                fts_updated: 0,
                embeddings_updated: 0,
            }
        );
        let dimensions: Vec<i64> = embedding_rows(&store)
            .into_iter()
            .filter(|row| row.1 == small.model_id())
            .map(|row| row.2)
            .collect();
        assert_eq!(dimensions, vec![128, 128]);
    }

    #[test]
    fn thai_content_is_preserved_and_bigram_indexed() {
        let mut store = store();
        let content = "จดจำบริบท memory persists across sessions";
        let memory = create(&mut store, content);
        store.reindex(&HashingEmbedder::default()).unwrap();

        // The authoritative memory keeps the original text.
        let loaded = store.get_memory(&memory.id).unwrap().unwrap();
        assert_eq!(loaded.content, content);

        // The derived FTS row is bigram-expanded for the Thai run, and keeps
        // the English words intact.
        let (stored_content, stored_tags): (String, String) = store
            .conn
            .query_row(
                "SELECT content, tags FROM memory_fts WHERE memory_id = ?1",
                [memory.id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        // NFKC decomposes SARA AM into NIKHAHIT + SARA AA, so the bigrams of
        // the last syllable are "จํ" and "ํา".
        assert!(
            stored_content
                .starts_with("\u{0E08}\u{0E14} \u{0E14}\u{0E08} \u{0E08}\u{0E4D} \u{0E4D}\u{0E32}"),
            "{stored_content}"
        );
        assert!(stored_content.contains("memory persists across sessions"));
        assert_eq!(stored_tags, "");
    }

    #[test]
    fn embedding_status_tracks_pending_work_and_model_changes() {
        let mut store = store();
        create(&mut store, "first memory");
        create(&mut store, "second memory");
        let small = HashingEmbedder::new(128);

        let before = store.embedding_status(&small).unwrap();
        assert_eq!(before.memories, 2);
        assert_eq!(before.embedded, 0);
        assert_eq!(before.pending, 2);
        assert!(before.model_changed);

        store.reindex(&small).unwrap();
        let after = store.embedding_status(&small).unwrap();
        assert_eq!(after.embedded, 2);
        assert_eq!(after.pending, 0);
        assert!(!after.model_changed);
        assert_eq!(after.active_model.as_deref(), Some(small.model_id()));
        assert_eq!(after.stored_models.len(), 1);

        // Another model is pending, not mixed into the active vectors.
        let default = HashingEmbedder::default();
        let switched = store.embedding_status(&default).unwrap();
        assert!(switched.model_changed);
        assert_eq!(switched.pending, 2);
        assert_eq!(switched.stored_models.len(), 1);
    }

    #[test]
    fn rebuild_keeps_other_models_vectors() {
        let mut store = store();
        create(&mut store, "first memory");
        create(&mut store, "second memory");
        let default = HashingEmbedder::default();
        let small = HashingEmbedder::new(128);
        store.reindex(&default).unwrap();
        store.reindex(&small).unwrap();
        assert_eq!(count(&store, "memory_embeddings"), 4);

        store.rebuild_index(&small).unwrap();
        assert_eq!(count(&store, "memory_embeddings"), 4);
        let default_rows = embedding_rows(&store)
            .into_iter()
            .filter(|row| row.1 == default.model_id())
            .count();
        assert_eq!(default_rows, 2);
    }

    #[test]
    fn prune_removes_inactive_models() {
        let mut store = store();
        create(&mut store, "first memory");
        let default = HashingEmbedder::default();
        let small = HashingEmbedder::new(128);
        store.reindex(&default).unwrap();
        store.reindex(&small).unwrap();
        assert_eq!(count(&store, "memory_embeddings"), 2);

        let removed = store.prune_embeddings(small.model_id()).unwrap();
        assert_eq!(removed, 1);
        assert_eq!(count(&store, "memory_embeddings"), 1);
        let remaining = embedding_rows(&store);
        assert!(remaining.iter().all(|row| row.1 == small.model_id()));
    }

    /// Fails on the first batch by returning the wrong number of vectors.
    #[derive(Debug)]
    struct FailingEmbedder;

    impl Embedder for FailingEmbedder {
        fn model_id(&self) -> &str {
            "failing-model"
        }
        fn dimensions(&self) -> usize {
            16
        }
        fn embed(&self, _text: &str) -> Vec<f32> {
            vec![0.0; 16]
        }
        fn embed_batch(&self, _texts: &[&str]) -> Vec<Vec<f32>> {
            Vec::new()
        }
    }

    #[test]
    fn interrupted_embedding_pass_rolls_back_and_resumes() {
        let mut store = store();
        create(&mut store, "first memory");
        create(&mut store, "second memory");

        let error = store.reindex(&FailingEmbedder).unwrap_err();
        assert!(error.to_string().contains("returned 0 vectors"), "{error}");
        // The transaction rolled back: nothing half-embedded, dirty rows intact.
        assert_eq!(count(&store, "memory_embeddings"), 0);
        let dirty: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM index_dirty", [], |row| row.get(0))
            .unwrap();
        assert_eq!(dirty, 2);

        // A working embedder picks up exactly the same work.
        let report = store.reindex(&HashingEmbedder::default()).unwrap();
        assert_eq!(report.embeddings_updated, 2);
        assert_eq!(count(&store, "memory_embeddings"), 2);
    }

    /// Records how the index calls the embedder.
    #[derive(Debug)]
    struct RecordingEmbedder {
        inner: HashingEmbedder,
        batches: std::sync::atomic::AtomicUsize,
        max_batch: std::sync::atomic::AtomicUsize,
    }

    impl Embedder for RecordingEmbedder {
        fn model_id(&self) -> &str {
            self.inner.model_id()
        }
        fn dimensions(&self) -> usize {
            self.inner.dimensions()
        }
        fn embed(&self, text: &str) -> Vec<f32> {
            self.inner.embed(text)
        }
        fn embed_batch(&self, texts: &[&str]) -> Vec<Vec<f32>> {
            self.batches
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.max_batch
                .fetch_max(texts.len(), std::sync::atomic::Ordering::SeqCst);
            texts.iter().map(|text| self.inner.embed(text)).collect()
        }
    }

    #[test]
    fn indexing_embeds_in_batches() {
        let mut store = store();
        for index in 0..3 {
            create(&mut store, &format!("memory {index}"));
        }
        let embedder = RecordingEmbedder {
            inner: HashingEmbedder::default(),
            batches: std::sync::atomic::AtomicUsize::new(0),
            max_batch: std::sync::atomic::AtomicUsize::new(0),
        };
        store.reindex(&embedder).unwrap();
        assert_eq!(
            embedder.batches.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        assert_eq!(
            embedder.max_batch.load(std::sync::atomic::Ordering::SeqCst),
            3
        );
    }
}

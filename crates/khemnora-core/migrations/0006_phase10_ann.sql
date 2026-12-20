-- KHEMNORA Phase 10: persistent, rebuildable IVF-Flat ANN index.
--
-- Everything here is derived from memory_embeddings and can be dropped and
-- rebuilt. It lives in the vault database so it is encrypted, backed up and
-- restored with the vault, and so publication is one SQLite transaction.

CREATE TABLE ann_meta (
    id                 INTEGER PRIMARY KEY CHECK (id = 1),
    format_version     INTEGER NOT NULL,
    model              TEXT NOT NULL,
    dimensions         INTEGER NOT NULL,
    metric             TEXT NOT NULL,
    normalization      TEXT NOT NULL,
    embedding_revision TEXT NOT NULL,
    nlist              INTEGER NOT NULL CHECK (nlist > 0),
    nprobe             INTEGER NOT NULL CHECK (nprobe > 0),
    trained_at         TEXT NOT NULL,
    generation         INTEGER NOT NULL,
    vector_count       INTEGER NOT NULL
);

CREATE TABLE ann_centroids (
    list_id INTEGER PRIMARY KEY,
    dim     INTEGER NOT NULL,
    vector  BLOB NOT NULL
);

CREATE TABLE ann_assignments (
    memory_id TEXT NOT NULL,
    model     TEXT NOT NULL,
    list_id   INTEGER NOT NULL REFERENCES ann_centroids(list_id) ON DELETE CASCADE,
    PRIMARY KEY (memory_id, model),
    FOREIGN KEY (memory_id, model)
        REFERENCES memory_embeddings(memory_id, model) ON DELETE CASCADE
);

CREATE INDEX idx_ann_assignments_list ON ann_assignments(list_id, memory_id);

-- Base candidate selection orders by importance then recency; without this it
-- sorts every visible memory on each query.
CREATE INDEX idx_memories_importance_updated
    ON memories(importance DESC, updated_at DESC, id);
-- The common active-only listing matches this partial index exactly, so the
-- planner can stop after LIMIT instead of sorting the whole vault.
CREATE INDEX idx_memories_active_importance
    ON memories(importance DESC, updated_at DESC, id) WHERE archived_at IS NULL;

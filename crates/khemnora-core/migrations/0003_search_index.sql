-- KHEMNORA Phase 3: derived search indexes.
-- Everything here is rebuildable from documents/memories.

CREATE VIRTUAL TABLE memory_fts USING fts5(
    memory_id UNINDEXED,
    content,
    abstraction,
    tags,
    tokenize = 'unicode61 remove_diacritics 2'
);

-- Tracks which content hash is currently indexed for a memory so reindexing
-- is incremental and stale entries are invalidated by hash mismatch.
CREATE TABLE search_index (
    memory_id  TEXT PRIMARY KEY REFERENCES memories(id) ON DELETE CASCADE,
    content_hash TEXT NOT NULL,
    indexed_at TEXT NOT NULL
);

CREATE TABLE memory_embeddings (
    memory_id  TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    model      TEXT NOT NULL,
    dim        INTEGER NOT NULL,
    vector     BLOB NOT NULL,
    content_hash TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (memory_id, model)
);
CREATE INDEX idx_memory_embeddings_model ON memory_embeddings(model);

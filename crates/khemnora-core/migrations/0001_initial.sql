-- KHEMNORA Phase 1: authoritative knowledge storage.
-- Authoritative data lives in documents/memories. Derived indexes come later and
-- must always be rebuildable from these tables.

CREATE TABLE documents (
    id           TEXT PRIMARY KEY,
    title        TEXT NOT NULL,
    media_type   TEXT NOT NULL DEFAULT 'text/plain',
    origin       TEXT,
    content      TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX idx_documents_updated ON documents(updated_at DESC);
CREATE INDEX idx_documents_hash ON documents(content_hash);

CREATE TABLE memories (
    id            TEXT PRIMARY KEY,
    kind          TEXT NOT NULL,
    content       TEXT NOT NULL,
    abstraction   TEXT,
    cue_anchors_json TEXT NOT NULL DEFAULT '[]',
    confidence    REAL NOT NULL DEFAULT 0.5 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    verification  TEXT NOT NULL DEFAULT 'unverified',
    importance    REAL NOT NULL DEFAULT 0.5 CHECK (importance >= 0.0 AND importance <= 1.0),
    valid_from    TEXT,
    valid_to      TEXT,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    archived_at   TEXT,
    revision      INTEGER NOT NULL DEFAULT 1,
    metadata_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX idx_memories_kind ON memories(kind);
CREATE INDEX idx_memories_updated ON memories(updated_at DESC);
CREATE INDEX idx_memories_archived ON memories(archived_at);

CREATE TABLE memory_sources (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    memory_id   TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    document_id TEXT REFERENCES documents(id) ON DELETE SET NULL,
    locator     TEXT,
    quote       TEXT,
    created_at  TEXT NOT NULL
);
CREATE INDEX idx_memory_sources_memory ON memory_sources(memory_id);
CREATE INDEX idx_memory_sources_document ON memory_sources(document_id);

CREATE TABLE tags (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE memory_tags (
    memory_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    tag_id    INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (memory_id, tag_id)
);
CREATE INDEX idx_memory_tags_tag ON memory_tags(tag_id);

CREATE TABLE memory_revisions (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    memory_id     TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    revision      INTEGER NOT NULL,
    change_kind   TEXT NOT NULL,
    note          TEXT,
    snapshot_json TEXT NOT NULL,
    changed_at    TEXT NOT NULL,
    UNIQUE (memory_id, revision)
);
CREATE INDEX idx_memory_revisions_memory ON memory_revisions(memory_id, revision DESC);

CREATE TABLE audit_log (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    at          TEXT NOT NULL,
    actor       TEXT NOT NULL,
    action      TEXT NOT NULL,
    entity_type TEXT NOT NULL,
    entity_id   TEXT,
    detail_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX idx_audit_entity ON audit_log(entity_type, entity_id);
CREATE INDEX idx_audit_at ON audit_log(at DESC);

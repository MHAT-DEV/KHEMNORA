-- KHEMNORA Phase 9: tamper-evident audit chain, protected checkpoints and
-- MCP client identities.
--
-- Additive only: existing audit rows keep their content and are chained by
-- the Rust backfill (audit::initialize_chain) after this migration commits.

ALTER TABLE audit_log ADD COLUMN event_id TEXT;
ALTER TABLE audit_log ADD COLUMN prev_hash TEXT;
ALTER TABLE audit_log ADD COLUMN entry_hash TEXT;
ALTER TABLE audit_log ADD COLUMN schema_version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE audit_log ADD COLUMN client_id TEXT;
ALTER TABLE audit_log ADD COLUMN session_id TEXT;
ALTER TABLE audit_log ADD COLUMN task_id TEXT;

CREATE UNIQUE INDEX idx_audit_event_id ON audit_log(event_id) WHERE event_id IS NOT NULL;
CREATE UNIQUE INDEX idx_audit_entry_hash ON audit_log(entry_hash) WHERE entry_hash IS NOT NULL;
-- One record per predecessor: a fork is a database-level error, not just a
-- verification finding.
CREATE UNIQUE INDEX idx_audit_prev_hash ON audit_log(prev_hash) WHERE prev_hash IS NOT NULL;

-- Singleton head of the audit chain, advanced in the same transaction as the
-- audit row it covers.
CREATE TABLE audit_chain (
    id        INTEGER PRIMARY KEY CHECK (id = 1),
    head_seq  INTEGER NOT NULL,
    head_hash TEXT NOT NULL
);

-- In-database copies of signed checkpoints. The external checkpoint file is
-- authoritative for truncation detection; these rows aid diagnosis.
CREATE TABLE audit_checkpoints (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    seq        INTEGER NOT NULL,
    head_hash  TEXT NOT NULL,
    created_at TEXT NOT NULL,
    signature  TEXT NOT NULL
);

-- MCP client identities. Tokens are stored only as SHA-256 hashes of a
-- high-entropy secret, never in plaintext.
CREATE TABLE mcp_clients (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE,
    token_hash     TEXT NOT NULL,
    capabilities   TEXT NOT NULL,
    task_scope     TEXT,
    created_at     TEXT NOT NULL,
    token_issued_at TEXT NOT NULL,
    token_generation TEXT NOT NULL DEFAULT '',
    expires_at     TEXT,
    revoked_at     TEXT,
    last_used_at   TEXT
);
CREATE INDEX idx_mcp_clients_token ON mcp_clients(token_hash);

-- Dirty set for incremental index synchronization. Triggers record exactly the
-- memories whose indexed text (or existence) changed, so a no-op reindex reads
-- no memory rows at all instead of scanning the whole vault.
CREATE TABLE index_dirty (
    memory_id TEXT PRIMARY KEY
);
INSERT INTO index_dirty (memory_id) SELECT id FROM memories;

CREATE TRIGGER trg_memories_index_insert AFTER INSERT ON memories BEGIN
    INSERT OR IGNORE INTO index_dirty (memory_id) VALUES (NEW.id);
END;
CREATE TRIGGER trg_memories_index_update AFTER UPDATE ON memories BEGIN
    INSERT OR IGNORE INTO index_dirty (memory_id) VALUES (NEW.id);
END;
CREATE TRIGGER trg_memories_index_delete AFTER DELETE ON memories BEGIN
    INSERT OR IGNORE INTO index_dirty (memory_id) VALUES (OLD.id);
END;
CREATE TRIGGER trg_memory_tags_index_insert AFTER INSERT ON memory_tags BEGIN
    INSERT OR IGNORE INTO index_dirty (memory_id) VALUES (NEW.memory_id);
END;
CREATE TRIGGER trg_memory_tags_index_delete AFTER DELETE ON memory_tags BEGIN
    INSERT OR IGNORE INTO index_dirty (memory_id) VALUES (OLD.memory_id);
END;

-- Active embedding model and index format. A change invalidates the whole
-- derived index without scanning the vault on every pass.
CREATE TABLE index_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

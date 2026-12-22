-- 0013 memory quality review
--
-- Forward path: v12 -> v13, purely additive. Stores one review decision per
-- computed quality issue. Issues themselves are derived on demand and are not
-- rows; this table never references or mutates memories.
--
-- Rollback path: restore the pre-migration backup (or drop
-- memory_quality_decisions). A v12 binary refuses a v13 vault rather than
-- running with a schema it does not know.
--
-- Mixed versions: an older binary must not open this vault. The migration
-- runner enforces that; no downgrade is attempted.

CREATE TABLE memory_quality_decisions (
    issue_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    memory_ids TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('dismissed', 'resolved')),
    note TEXT,
    actor TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX idx_memory_quality_decisions_status
    ON memory_quality_decisions (status, updated_at);

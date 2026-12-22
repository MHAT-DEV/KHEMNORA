-- KHEMNORA 0.3.2: self-learning retrieval and memory evolution.
--
-- Additive only. The 0.3.0/0.3.1 cognitive tables, memories, documents,
-- graph, claims, proposals, organization and audit stay intact.
--
-- Forward path: v10 -> apply transactionally -> v11.
-- Rollback: restore the pre-migration backup. A v10 binary refuses a v11 vault.

-- ------------------------------------------------ retrieval learning stats
-- One row aggregates every retrieval and every feedback label for a memory
-- inside one context. Aggregates are used instead of a per-query log so the
-- table stays bounded on a local vault.
CREATE TABLE retrieval_context_stats (
    context_key     TEXT NOT NULL,
    memory_id       TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    retrievals      INTEGER NOT NULL DEFAULT 0 CHECK (retrievals >= 0),
    positive        INTEGER NOT NULL DEFAULT 0 CHECK (positive >= 0),
    negative        INTEGER NOT NULL DEFAULT 0 CHECK (negative >= 0),
    caution         INTEGER NOT NULL DEFAULT 0 CHECK (caution >= 0),
    utility         REAL NOT NULL DEFAULT 0.5 CHECK (utility >= 0.0 AND utility <= 1.0),
    feature_sums_json TEXT NOT NULL DEFAULT '{}',
    last_retrieved_at TEXT,
    last_labeled_at TEXT,
    updated_at      TEXT NOT NULL,
    PRIMARY KEY (context_key, memory_id)
);
CREATE INDEX idx_retrieval_context_stats_memory
    ON retrieval_context_stats(memory_id);
CREATE INDEX idx_retrieval_context_stats_context
    ON retrieval_context_stats(context_key, utility DESC, updated_at DESC);

-- Learned multipliers over the base retrieval signals. One row per context;
-- context_key is 'global', 'project:<id>' or 'task:<normalized terms>'.
CREATE TABLE retrieval_learning_weights (
    context_key      TEXT PRIMARY KEY,
    weights_json     TEXT NOT NULL,
    samples          INTEGER NOT NULL DEFAULT 0 CHECK (samples >= 0),
    positive_samples INTEGER NOT NULL DEFAULT 0 CHECK (positive_samples >= 0),
    negative_samples INTEGER NOT NULL DEFAULT 0 CHECK (negative_samples >= 0),
    updates          INTEGER NOT NULL DEFAULT 0 CHECK (updates >= 0),
    enabled          INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    updated_at       TEXT NOT NULL
);

-- Every accepted weight change is reversible from its before/after snapshot.
CREATE TABLE retrieval_learning_history (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    context_key  TEXT NOT NULL,
    before_json  TEXT NOT NULL,
    after_json   TEXT NOT NULL,
    sample_count INTEGER NOT NULL DEFAULT 0,
    reason       TEXT NOT NULL,
    actor        TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    reverted_at  TEXT
);
CREATE INDEX idx_retrieval_learning_history_context
    ON retrieval_learning_history(context_key, created_at DESC);

-- ------------------------------------------------ memory utility estimates
-- Retrieval utility is separate from knowledge confidence and verification.
-- A frequently useful memory is not thereby a verified fact.
CREATE TABLE memory_utility_estimates (
    memory_id          TEXT PRIMARY KEY REFERENCES memories(id) ON DELETE CASCADE,
    long_term          REAL NOT NULL DEFAULT 0.5 CHECK (long_term >= 0.0 AND long_term <= 1.0),
    context_utility_json TEXT NOT NULL DEFAULT '{}',
    confidence         REAL NOT NULL DEFAULT 0.5 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    temporal_decay     REAL NOT NULL DEFAULT 1.0 CHECK (temporal_decay >= 0.0 AND temporal_decay <= 1.0),
    redundancy_penalty REAL NOT NULL DEFAULT 0.0 CHECK (redundancy_penalty >= 0.0 AND redundancy_penalty <= 1.0),
    source_reliability REAL NOT NULL DEFAULT 0.5 CHECK (source_reliability >= 0.0 AND source_reliability <= 1.0),
    explanation_json   TEXT NOT NULL DEFAULT '[]',
    updated_at         TEXT NOT NULL
);
CREATE INDEX idx_memory_utility_estimates_long_term
    ON memory_utility_estimates(long_term DESC);

CREATE TABLE memory_utility_history (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    memory_id   TEXT REFERENCES memories(id) ON DELETE SET NULL,
    before_utility REAL,
    after_utility  REAL,
    before_json TEXT,
    after_json  TEXT,
    reason      TEXT NOT NULL,
    source      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    reverted_at TEXT
);
CREATE INDEX idx_memory_utility_history_memory
    ON memory_utility_history(memory_id, created_at DESC);

-- ------------------------------------------------------ memory evolution
CREATE TABLE memory_evolution_runs (
    id             TEXT PRIMARY KEY,
    scope          TEXT NOT NULL,
    status         TEXT NOT NULL DEFAULT 'running'
                   CHECK (status IN ('running', 'completed', 'failed')),
    findings_json  TEXT NOT NULL DEFAULT '[]',
    proposal_count INTEGER NOT NULL DEFAULT 0 CHECK (proposal_count >= 0),
    last_error     TEXT,
    created_at     TEXT NOT NULL,
    completed_at   TEXT
);
CREATE INDEX idx_memory_evolution_runs_scope
    ON memory_evolution_runs(scope, created_at DESC);

-- ------------------------------------------------ existing table extensions
ALTER TABLE memory_usage ADD COLUMN caution_marks INTEGER NOT NULL DEFAULT 0;
ALTER TABLE memory_usage ADD COLUMN last_context_key TEXT;
ALTER TABLE memory_usage ADD COLUMN utility_samples INTEGER NOT NULL DEFAULT 0;

-- Memories returned together, so "frequently retrieved together" is a real
-- observation instead of a rebuild of the graph. Pairs are canonical
-- (memory_a < memory_b) and pruned by count in bounded maintenance.
CREATE TABLE retrieval_cooccurrence (
    context_key TEXT NOT NULL,
    memory_a    TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    memory_b    TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    count       INTEGER NOT NULL DEFAULT 0 CHECK (count >= 0),
    last_at     TEXT NOT NULL,
    PRIMARY KEY (context_key, memory_a, memory_b),
    CHECK (memory_a < memory_b)
);
CREATE INDEX idx_retrieval_cooccurrence_count
    ON retrieval_cooccurrence(context_key, count DESC, last_at DESC);

ALTER TABLE task_feedback ADD COLUMN learning_applied INTEGER NOT NULL DEFAULT 0;
ALTER TABLE task_feedback ADD COLUMN learning_context_key TEXT;

-- Adaptive retrieval is on by default, but it only re-ranks after enough
-- labelled samples exist; before that every multiplier is exactly 1.0.
INSERT INTO cognitive_settings (key, value_json, updated_at) VALUES (
    'adaptive_retrieval',
    '{"enabled":true,"learning_rate":0.15,"max_multiplier_delta":0.35,"min_positive":2,"min_negative":2,"decay_per_day":0.02,"max_contexts":500}',
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
);

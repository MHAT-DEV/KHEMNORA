-- KHEMNORA 0.3.0: multi-layered cognitive and agentic memory.
--
-- Additive only. Existing memories, documents, entities, claims,
-- consolidation proposals, revisions, audit rows and organization tables are
-- preserved. Every table here is authoritative cognitive state (not a
-- rebuildable search index), so it participates in backup, restore and vault
-- encryption like the rest of the database.
--
-- Forward path: v8 vault -> apply this migration transactionally -> v9.
-- Rollback path: restore the pre-migration backup; there is no destructive
-- down migration. A v8 binary refuses to open a v9 vault instead of risking
-- writes it does not understand.

-- ------------------------------------------------------------ working memory
-- A working session is a bounded context for one agent, task or project. It
-- expires; expired rows are kept for inspection until explicitly pruned.
CREATE TABLE working_sessions (
    id           TEXT PRIMARY KEY,
    agent_id     TEXT NOT NULL DEFAULT '',
    project_id   TEXT,
    goal         TEXT,
    status       TEXT NOT NULL DEFAULT 'active'
                 CHECK (status IN ('active', 'closed', 'expired')),
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    expires_at   TEXT
);
CREATE INDEX idx_working_sessions_status ON working_sessions(status, expires_at);
CREATE INDEX idx_working_sessions_agent ON working_sessions(agent_id, updated_at DESC);
CREATE INDEX idx_working_sessions_project ON working_sessions(project_id, updated_at DESC)
    WHERE project_id IS NOT NULL;

-- One item of active context. It may reference an authoritative memory or
-- carry scratch content (a goal, a question, an observation). Deleting the
-- memory keeps the scratch item (SET NULL) instead of destroying context.
CREATE TABLE working_items (
    id           TEXT PRIMARY KEY,
    session_id   TEXT NOT NULL REFERENCES working_sessions(id) ON DELETE CASCADE,
    role         TEXT NOT NULL
                 CHECK (role IN ('goal', 'task', 'observation', 'hypothesis',
                                 'retrieved', 'decision', 'question', 'note')),
    memory_id    TEXT REFERENCES memories(id) ON DELETE SET NULL,
    content      TEXT NOT NULL,
    content_key  TEXT NOT NULL,
    importance   REAL NOT NULL DEFAULT 0.5
                 CHECK (importance >= 0.0 AND importance <= 1.0),
    pinned       INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    expires_at   TEXT,
    UNIQUE (session_id, role, content_key)
);
CREATE INDEX idx_working_items_session ON working_items(session_id, pinned DESC, importance DESC);
CREATE INDEX idx_working_items_memory ON working_items(memory_id)
    WHERE memory_id IS NOT NULL;
CREATE INDEX idx_working_items_expiry ON working_items(expires_at)
    WHERE expires_at IS NOT NULL;

-- ------------------------------------------------------------- usage signals
-- Retrieval and feedback counters adjust relevance from observed use. Absence
-- of a row means "never used", never a fabricated positive score.
CREATE TABLE memory_usage (
    memory_id        TEXT PRIMARY KEY REFERENCES memories(id) ON DELETE CASCADE,
    retrieval_count  INTEGER NOT NULL DEFAULT 0 CHECK (retrieval_count >= 0),
    positive_feedback INTEGER NOT NULL DEFAULT 0 CHECK (positive_feedback >= 0),
    negative_feedback INTEGER NOT NULL DEFAULT 0 CHECK (negative_feedback >= 0),
    utility          REAL NOT NULL DEFAULT 0.5
                     CHECK (utility >= 0.0 AND utility <= 1.0),
    last_retrieved_at TEXT,
    last_feedback_at TEXT,
    updated_at       TEXT NOT NULL
);
CREATE INDEX idx_memory_usage_utility ON memory_usage(utility DESC);

-- ----------------------------------------------------------- autonomy policy
-- Most specific scope wins: memory > project > agent > global. Policies only
-- govern cognitive-engine operations; the existing explicit CLI/MCP/desktop
-- commands keep their own capability checks.
CREATE TABLE autonomy_policies (
    id            TEXT PRIMARY KEY,
    scope_kind    TEXT NOT NULL CHECK (scope_kind IN ('global', 'agent', 'project', 'memory')),
    scope_id      TEXT NOT NULL DEFAULT '',
    autonomy      TEXT NOT NULL DEFAULT 'assisted'
                  CHECK (autonomy IN ('observe', 'assisted', 'autonomous', 'restricted')),
    allowed_kinds_json TEXT NOT NULL DEFAULT '[]',
    allowed_operations_json TEXT NOT NULL DEFAULT '[]',
    require_approval_json TEXT NOT NULL DEFAULT '[]',
    max_auto_importance REAL
                  CHECK (max_auto_importance IS NULL OR
                         (max_auto_importance >= 0.0 AND max_auto_importance <= 1.0)),
    allow_sensitive INTEGER NOT NULL DEFAULT 0 CHECK (allow_sensitive IN (0, 1)),
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    UNIQUE (scope_kind, scope_id)
);

-- ------------------------------------------------------- agentic proposals
-- A proposal is a prepared, explainable memory change. Nothing is applied by
-- creating one. `payload_json` is the forward operation; history rows keep the
-- before/after snapshots needed to explain and reverse an apply.
CREATE TABLE memory_proposals (
    id             TEXT PRIMARY KEY,
    kind           TEXT NOT NULL,
    target_memory_id TEXT REFERENCES memories(id) ON DELETE SET NULL,
    payload_json   TEXT NOT NULL,
    rationale      TEXT NOT NULL,
    confidence     REAL CHECK (confidence IS NULL OR
                               (confidence >= 0.0 AND confidence <= 1.0)),
    status         TEXT NOT NULL DEFAULT 'proposed'
                   CHECK (status IN ('proposed', 'approved', 'rejected',
                                     'applied', 'reverted', 'failed')),
    requested_by   TEXT NOT NULL,
    idempotency_key TEXT UNIQUE,
    last_error     TEXT,
    created_at     TEXT NOT NULL,
    reviewed_at    TEXT,
    reviewed_by    TEXT,
    applied_at     TEXT,
    reverted_at    TEXT
);
CREATE INDEX idx_memory_proposals_status ON memory_proposals(status, created_at);
CREATE INDEX idx_memory_proposals_target ON memory_proposals(target_memory_id, created_at);

CREATE TABLE memory_proposal_history (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    proposal_id TEXT NOT NULL REFERENCES memory_proposals(id) ON DELETE CASCADE,
    action      TEXT NOT NULL,
    before_json TEXT,
    after_json  TEXT,
    actor       TEXT NOT NULL,
    created_at  TEXT NOT NULL
);
CREATE INDEX idx_memory_proposal_history ON memory_proposal_history(proposal_id, id);

-- ------------------------------------------------------- durable event queue
-- Outbox for asynchronous derived work. Source rows are committed before an
-- event is claimed. `event_key` makes enqueue and replay idempotent; a claim
-- is a compare-and-set on status and lock owner.
CREATE TABLE memory_events (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    event_key    TEXT NOT NULL UNIQUE,
    kind         TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    status       TEXT NOT NULL DEFAULT 'pending'
                 CHECK (status IN ('pending', 'processing', 'done', 'failed', 'dead')),
    attempts     INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    available_at TEXT NOT NULL,
    locked_at    TEXT,
    locked_by    TEXT,
    last_error   TEXT,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    processed_at TEXT
);
CREATE INDEX idx_memory_events_claim ON memory_events(status, available_at, id);
CREATE INDEX idx_memory_events_kind ON memory_events(kind, status);

-- ------------------------------------------------------------ reflection runs
-- Findings are proposals and advisory text. A reflection run never edits a
-- memory, an executable file or its own policy.
CREATE TABLE reflection_runs (
    id          TEXT PRIMARY KEY,
    scope       TEXT NOT NULL,
    window_start TEXT,
    window_end  TEXT,
    status      TEXT NOT NULL DEFAULT 'running'
                CHECK (status IN ('running', 'completed', 'failed')),
    findings_json TEXT NOT NULL DEFAULT '[]',
    proposal_count INTEGER NOT NULL DEFAULT 0 CHECK (proposal_count >= 0),
    last_error  TEXT,
    created_at  TEXT NOT NULL,
    completed_at TEXT
);
CREATE INDEX idx_reflection_runs_scope ON reflection_runs(scope, created_at DESC);

-- The default policy is Assisted: the cognitive engine prepares changes but
-- does not apply them until reviewed. Existing direct commands are unaffected.
INSERT INTO autonomy_policies (
    id, scope_kind, scope_id, autonomy, created_at, updated_at
) VALUES (
    'policy-global-default', 'global', '', 'assisted',
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
);

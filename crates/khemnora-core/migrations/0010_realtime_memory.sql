-- KHEMNORA 0.3.1: real-time agentic memory engine.
--
-- Additive only. The 0.3.0 cognitive tables, memories, documents, graph,
-- claims, proposals, organization and audit stay intact. New tables hold
-- decision evidence, protection limits, task feedback, maintenance tasks and
-- configurable scoring weights.
--
-- Forward path: v9 -> apply transactionally -> v10.
-- Rollback: restore the pre-migration backup. A v9 binary refuses a v10 vault.

-- ------------------------------------------------------- decision evidence
-- Every observation that passes candidate extraction gets one row, including
-- ignored and duplicate observations. This is the activity feed and the
-- explanation trail; it is not a second memory store.
CREATE TABLE memory_decisions (
    id            TEXT PRIMARY KEY,
    agent_id      TEXT NOT NULL,
    project_id    TEXT,
    session_id    TEXT,
    content       TEXT NOT NULL,
    content_key   TEXT NOT NULL,
    decision      TEXT NOT NULL
                  CHECK (decision IN ('remember', 'enrich', 'associate',
                                      'conflict', 'ignore')),
    layer         TEXT,
    memory_id     TEXT REFERENCES memories(id) ON DELETE SET NULL,
    duplicate_of  TEXT REFERENCES memories(id) ON DELETE SET NULL,
    proposal_id   TEXT REFERENCES memory_proposals(id) ON DELETE SET NULL,
    conflict_ids_json TEXT NOT NULL DEFAULT '[]',
    association_ids_json TEXT NOT NULL DEFAULT '[]',
    score_json    TEXT NOT NULL DEFAULT '{}',
    policy_json   TEXT NOT NULL DEFAULT '{}',
    importance_delta REAL,
    lifecycle     TEXT,
    rationale     TEXT NOT NULL,
    created_at    TEXT NOT NULL
);
CREATE INDEX idx_memory_decisions_agent ON memory_decisions(agent_id, created_at DESC);
CREATE INDEX idx_memory_decisions_memory ON memory_decisions(memory_id, created_at DESC);
CREATE INDEX idx_memory_decisions_decision ON memory_decisions(decision, created_at DESC);
CREATE INDEX idx_memory_decisions_key ON memory_decisions(content_key);

-- --------------------------------------------------------- protection limits
-- Most specific scope wins: project > agent > global. Zero means "no new
-- operation of that kind"; NULL means unlimited.
CREATE TABLE memory_limits (
    id          TEXT PRIMARY KEY,
    scope_kind  TEXT NOT NULL CHECK (scope_kind IN ('global', 'agent', 'project')),
    scope_id    TEXT NOT NULL DEFAULT '',
    max_creations_per_hour INTEGER CHECK (max_creations_per_hour IS NULL OR max_creations_per_hour >= 0),
    max_proposals_per_hour INTEGER CHECK (max_proposals_per_hour IS NULL OR max_proposals_per_hour >= 0),
    max_open_working_sessions INTEGER CHECK (max_open_working_sessions IS NULL OR max_open_working_sessions >= 0),
    max_reflection_proposals INTEGER CHECK (max_reflection_proposals IS NULL OR max_reflection_proposals >= 0),
    max_events_per_run INTEGER CHECK (max_events_per_run IS NULL OR max_events_per_run > 0),
    max_auto_importance REAL CHECK (max_auto_importance IS NULL OR
                                   (max_auto_importance >= 0.0 AND max_auto_importance <= 1.0)),
    protected_kinds_json TEXT NOT NULL DEFAULT '[]',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    UNIQUE (scope_kind, scope_id)
);

INSERT INTO memory_limits (
    id, scope_kind, scope_id, max_creations_per_hour, max_proposals_per_hour,
    max_open_working_sessions, max_reflection_proposals, max_events_per_run,
    protected_kinds_json, created_at, updated_at
) VALUES (
    'limits-global-default', 'global', '', 120, 240, 8, 20, 100,
    '["semantic"]',
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
);

-- ------------------------------------------------------------- task feedback
CREATE TABLE task_feedback (
    id          TEXT PRIMARY KEY,
    task        TEXT NOT NULL,
    agent_id    TEXT,
    project_id  TEXT,
    useful_memory_ids_json TEXT NOT NULL DEFAULT '[]',
    irrelevant_memory_ids_json TEXT NOT NULL DEFAULT '[]',
    missing_information_json TEXT NOT NULL DEFAULT '[]',
    outdated_memory_ids_json TEXT NOT NULL DEFAULT '[]',
    successful_procedure_ids_json TEXT NOT NULL DEFAULT '[]',
    failed_procedure_ids_json TEXT NOT NULL DEFAULT '[]',
    new_knowledge_json TEXT NOT NULL DEFAULT '[]',
    self_evaluation TEXT,
    applied     INTEGER NOT NULL DEFAULT 0 CHECK (applied IN (0, 1)),
    created_at  TEXT NOT NULL
);
CREATE INDEX idx_task_feedback_agent ON task_feedback(agent_id, created_at DESC);

-- One reversible adjustment per memory and feedback row.
CREATE TABLE feedback_adjustments (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    feedback_id TEXT NOT NULL REFERENCES task_feedback(id) ON DELETE CASCADE,
    memory_id   TEXT REFERENCES memories(id) ON DELETE SET NULL,
    signal      TEXT NOT NULL,
    before_utility REAL,
    after_utility REAL,
    applied_at  TEXT NOT NULL,
    reverted_at TEXT
);
CREATE INDEX idx_feedback_adjustments_feedback ON feedback_adjustments(feedback_id);
CREATE INDEX idx_feedback_adjustments_memory ON feedback_adjustments(memory_id, applied_at DESC);

-- -------------------------------------------------------- maintenance tasks
CREATE TABLE maintenance_tasks (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'pending'
                CHECK (status IN ('pending', 'running', 'completed', 'failed', 'cancelled')),
    cursor      TEXT,
    processed   INTEGER NOT NULL DEFAULT 0 CHECK (processed >= 0),
    total       INTEGER CHECK (total IS NULL OR total >= 0),
    batch_size  INTEGER NOT NULL DEFAULT 50 CHECK (batch_size > 0),
    max_batches INTEGER CHECK (max_batches IS NULL OR max_batches > 0),
    attempts    INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    last_error  TEXT,
    payload_json TEXT NOT NULL DEFAULT '{}',
    result_json TEXT NOT NULL DEFAULT '{}',
    created_by  TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    started_at  TEXT,
    finished_at TEXT,
    cancel_requested_at TEXT
);
CREATE INDEX idx_maintenance_tasks_status ON maintenance_tasks(status, created_at);
CREATE INDEX idx_maintenance_tasks_kind ON maintenance_tasks(kind, status);

-- --------------------------------------------------------------- settings
CREATE TABLE cognitive_settings (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Default score weights. Contradiction is a penalty, so the positive weights
-- sum to 0.92 and a perfect memory with contradiction risk 1 cannot exceed 1.
INSERT INTO cognitive_settings (key, value_json, updated_at) VALUES (
    'score_weights',
    '{"novelty":0.16,"goal_relevance":0.14,"long_term_usefulness":0.12,"recurrence":0.06,"user_importance":0.10,"source_reliability":0.08,"confidence":0.08,"temporal_freshness":0.07,"retrieval_frequency":0.05,"relationship_density":0.06,"contradiction_risk":0.08}',
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
);

-- KHEMNORA Phase 11: knowledge intelligence and temporal reasoning.
--
-- Additive only. Existing memory ids, entity ids, relationships, sources,
-- revisions and audit rows are preserved. Every table here is authoritative
-- knowledge metadata, not a rebuildable search index, so it participates in
-- backup, restore and vault encryption like the rest of the database.

-- ---------------------------------------------------------------- entities
-- Alias provenance and language. Existing aliases keep working: the new
-- columns have defaults and the primary key is unchanged.
ALTER TABLE entity_aliases ADD COLUMN alias_kind TEXT NOT NULL DEFAULT 'alias';
ALTER TABLE entity_aliases ADD COLUMN language TEXT;
ALTER TABLE entity_aliases ADD COLUMN confidence REAL NOT NULL DEFAULT 0.5
    CHECK (confidence >= 0.0 AND confidence <= 1.0);
ALTER TABLE entity_aliases ADD COLUMN source_memory_id TEXT REFERENCES memories(id) ON DELETE SET NULL;
ALTER TABLE entity_aliases ADD COLUMN created_at TEXT;

-- A merged entity is kept as a redirect, never deleted. Active lookups skip
-- rows with merged_into set and follow the redirect explicitly.
ALTER TABLE entities ADD COLUMN merged_into TEXT REFERENCES entities(id);
ALTER TABLE entities ADD COLUMN merged_at TEXT;
CREATE INDEX idx_entities_merged_into ON entities(merged_into)
    WHERE merged_into IS NOT NULL;

-- Memory-to-entity links carry their own confidence and provenance.
ALTER TABLE memory_entities ADD COLUMN confidence REAL NOT NULL DEFAULT 0.5
    CHECK (confidence >= 0.0 AND confidence <= 1.0);
ALTER TABLE memory_entities ADD COLUMN provenance_json TEXT NOT NULL DEFAULT '{}';

-- ------------------------------------------------------------------ claims
-- A claim is one subject-predicate-object assertion with separate valid time
-- (when the fact was true) and transaction time (when KHEMNORA believed it).
-- Claims are never rewritten in place: a correction closes tx_to on the old
-- row and inserts a new one.
CREATE TABLE claims (
    id                 TEXT PRIMARY KEY,
    memory_id          TEXT REFERENCES memories(id) ON DELETE SET NULL,
    subject_entity_id  TEXT REFERENCES entities(id) ON DELETE SET NULL,
    subject_text       TEXT NOT NULL,
    subject_key        TEXT NOT NULL,
    predicate          TEXT NOT NULL,
    object_text        TEXT NOT NULL,
    object_entity_id   TEXT REFERENCES entities(id) ON DELETE SET NULL,
    object_number      REAL,
    object_unit        TEXT,
    polarity           INTEGER NOT NULL DEFAULT 1 CHECK (polarity IN (-1, 1)),
    scope_json         TEXT NOT NULL DEFAULT '{}',
    valid_from         TEXT,
    valid_to           TEXT,
    tx_from            TEXT NOT NULL,
    tx_to              TEXT,
    confidence         REAL CHECK (confidence IS NULL OR (confidence >= 0.0 AND confidence <= 1.0)),
    confidence_basis_json TEXT NOT NULL DEFAULT '{}',
    status             TEXT NOT NULL DEFAULT 'asserted',
    superseded_by      TEXT REFERENCES claims(id),
    content_key        TEXT NOT NULL,
    created_at         TEXT NOT NULL,
    updated_at         TEXT NOT NULL,
    metadata_json      TEXT NOT NULL DEFAULT '{}',
    CHECK (valid_from IS NULL OR valid_to IS NULL OR valid_from <= valid_to),
    CHECK (tx_to IS NULL OR tx_from <= tx_to),
    CHECK (superseded_by IS NULL OR superseded_by <> id)
);
CREATE INDEX idx_claims_memory ON claims(memory_id);
CREATE INDEX idx_claims_subject_predicate ON claims(subject_key, predicate);
CREATE INDEX idx_claims_content_key ON claims(content_key);
CREATE INDEX idx_claims_valid ON claims(valid_from, valid_to);
CREATE INDEX idx_claims_tx ON claims(tx_from, tx_to);
CREATE INDEX idx_claims_status ON claims(status);

-- Evidence attached to a claim. A memory source is preferred; a document and
-- quote can be recorded directly when the claim did not come from a memory.
CREATE TABLE claim_evidence (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    claim_id          TEXT NOT NULL REFERENCES claims(id) ON DELETE CASCADE,
    memory_source_id  INTEGER REFERENCES memory_sources(id) ON DELETE SET NULL,
    document_id       TEXT REFERENCES documents(id) ON DELETE SET NULL,
    locator           TEXT,
    quote             TEXT,
    source_reliability REAL CHECK (source_reliability IS NULL OR
        (source_reliability >= 0.0 AND source_reliability <= 1.0)),
    reliability_basis TEXT NOT NULL DEFAULT 'unknown',
    created_at        TEXT NOT NULL
);
CREATE INDEX idx_claim_evidence_claim ON claim_evidence(claim_id);
CREATE INDEX idx_claim_evidence_document ON claim_evidence(document_id)
    WHERE document_id IS NOT NULL;

-- Explicit reliability per source. Absence of a row means "unknown", never a
-- fabricated default: readers report the default 0.5 basis as unknown.
CREATE TABLE source_reliability (
    source_key   TEXT PRIMARY KEY,
    reliability  REAL NOT NULL CHECK (reliability >= 0.0 AND reliability <= 1.0),
    basis        TEXT NOT NULL,
    evidence_count INTEGER NOT NULL DEFAULT 0 CHECK (evidence_count >= 0),
    updated_at   TEXT NOT NULL
);

-- -------------------------------------------------- knowledge relations
-- Candidate or reviewed relationships between memories, claims or entities.
-- Similarity is recorded as a candidate; it is never treated as truth.
CREATE TABLE knowledge_relations (
    id          TEXT PRIMARY KEY,
    left_kind   TEXT NOT NULL,
    left_id     TEXT NOT NULL,
    right_kind  TEXT NOT NULL,
    right_id    TEXT NOT NULL,
    relation    TEXT NOT NULL,
    score       REAL NOT NULL CHECK (score >= 0.0 AND score <= 1.0),
    reasons_json TEXT NOT NULL DEFAULT '[]',
    status      TEXT NOT NULL DEFAULT 'candidate',
    created_at  TEXT NOT NULL,
    reviewed_at TEXT,
    reviewed_by TEXT,
    CHECK (left_kind <> right_kind OR left_id <> right_id),
    UNIQUE (left_kind, left_id, right_kind, right_id, relation)
);
CREATE INDEX idx_knowledge_relations_left ON knowledge_relations(left_kind, left_id);
CREATE INDEX idx_knowledge_relations_right ON knowledge_relations(right_kind, right_id);
CREATE INDEX idx_knowledge_relations_relation ON knowledge_relations(relation, status);

-- ------------------------------------------------------- consolidation
CREATE TABLE consolidation_proposals (
    id             TEXT PRIMARY KEY,
    kind           TEXT NOT NULL,
    target_kind    TEXT NOT NULL,
    target_id      TEXT NOT NULL,
    member_ids_json TEXT NOT NULL,
    rationale      TEXT,
    preview_json   TEXT NOT NULL,
    status         TEXT NOT NULL DEFAULT 'proposed',
    requested_by   TEXT NOT NULL,
    created_at     TEXT NOT NULL,
    reviewed_at    TEXT,
    reviewed_by    TEXT,
    applied_at     TEXT,
    reverted_at    TEXT
);
CREATE INDEX idx_consolidation_status ON consolidation_proposals(status, created_at);

CREATE TABLE consolidation_history (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    proposal_id TEXT NOT NULL REFERENCES consolidation_proposals(id),
    action      TEXT NOT NULL,
    before_json TEXT NOT NULL,
    after_json  TEXT NOT NULL,
    actor       TEXT NOT NULL,
    created_at  TEXT NOT NULL
);
CREATE INDEX idx_consolidation_history_proposal ON consolidation_history(proposal_id, id);

-- Snapshot of an applied entity merge. Kept even if an entity is later removed
-- so the merge remains explainable.
CREATE TABLE entity_merge_history (
    id            TEXT PRIMARY KEY,
    proposal_id   TEXT,
    source_id     TEXT NOT NULL,
    target_id     TEXT NOT NULL,
    snapshot_json TEXT NOT NULL,
    note          TEXT,
    actor         TEXT NOT NULL,
    applied_at    TEXT NOT NULL,
    reverted_at   TEXT
);
CREATE INDEX idx_entity_merge_history_source ON entity_merge_history(source_id);
CREATE INDEX idx_entity_merge_history_target ON entity_merge_history(target_id);

-- --------------------------------------------------------- background jobs
CREATE TABLE knowledge_jobs (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'pending',
    cursor      TEXT,
    processed   INTEGER NOT NULL DEFAULT 0 CHECK (processed >= 0),
    total       INTEGER CHECK (total IS NULL OR total >= 0),
    batch_size  INTEGER NOT NULL DEFAULT 50 CHECK (batch_size > 0),
    max_batches INTEGER,
    last_error  TEXT,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    finished_at TEXT
);
CREATE INDEX idx_knowledge_jobs_status ON knowledge_jobs(status, created_at);

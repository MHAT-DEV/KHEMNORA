-- KHEMNORA Phase 2: entities, typed relationships, graph and memory links.

CREATE TABLE entities (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    normalized_name TEXT NOT NULL,
    entity_type     TEXT NOT NULL DEFAULT 'concept',
    description     TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    metadata_json   TEXT NOT NULL DEFAULT '{}',
    UNIQUE (normalized_name, entity_type)
);
CREATE INDEX idx_entities_normalized ON entities(normalized_name);
CREATE INDEX idx_entities_type ON entities(entity_type);

CREATE TABLE entity_aliases (
    entity_id      TEXT NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
    alias          TEXT NOT NULL,
    normalized_alias TEXT NOT NULL,
    PRIMARY KEY (entity_id, normalized_alias)
);
CREATE INDEX idx_entity_aliases_normalized ON entity_aliases(normalized_alias);

CREATE TABLE memory_entities (
    memory_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    entity_id TEXT NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
    role      TEXT NOT NULL DEFAULT 'mentioned',
    PRIMARY KEY (memory_id, entity_id, role)
);
CREATE INDEX idx_memory_entities_entity ON memory_entities(entity_id);

CREATE TABLE relationships (
    id               TEXT PRIMARY KEY,
    from_entity_id   TEXT NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
    to_entity_id     TEXT NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
    relation_type    TEXT NOT NULL,
    confidence       REAL NOT NULL DEFAULT 0.5 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    valid_from       TEXT,
    valid_to         TEXT,
    source_memory_id TEXT REFERENCES memories(id) ON DELETE SET NULL,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL,
    metadata_json    TEXT NOT NULL DEFAULT '{}',
    CHECK (from_entity_id <> to_entity_id)
);
CREATE INDEX idx_relationships_from ON relationships(from_entity_id, relation_type);
CREATE INDEX idx_relationships_to ON relationships(to_entity_id, relation_type);
CREATE UNIQUE INDEX idx_relationships_unique
    ON relationships(from_entity_id, to_entity_id, relation_type);

CREATE TABLE memory_links (
    from_memory_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    to_memory_id   TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    link_type      TEXT NOT NULL,
    created_at     TEXT NOT NULL,
    PRIMARY KEY (from_memory_id, to_memory_id, link_type),
    CHECK (from_memory_id <> to_memory_id)
);
CREATE INDEX idx_memory_links_to ON memory_links(to_memory_id);

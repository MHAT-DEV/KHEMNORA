-- KHEMNORA Evolution: human knowledge organization.
--
-- Additive only. Spaces and collections organize existing knowledge; they do
-- not own it, copy it or act as security boundaries. Deleting organization
-- never deletes a memory or a document. Existing ids, revisions, provenance,
-- graph edges and audit rows are untouched.

CREATE TABLE spaces (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    description TEXT,
    position    INTEGER NOT NULL DEFAULT 0,
    archived_at TEXT,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_spaces_name ON spaces(name);
CREATE INDEX idx_spaces_position ON spaces(position, name);

-- A collection is a node of a tree inside one space. Moving a collection
-- changes parent_id only; its memberships follow the collection id.
CREATE TABLE collections (
    id          TEXT PRIMARY KEY,
    space_id    TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    parent_id   TEXT REFERENCES collections(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    description TEXT,
    position    INTEGER NOT NULL DEFAULT 0,
    archived_at TEXT,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    CHECK (parent_id IS NULL OR parent_id <> id)
);
CREATE INDEX idx_collections_space ON collections(space_id, position);
CREATE INDEX idx_collections_parent ON collections(parent_id, position);

-- Membership is many-to-many over the existing knowledge identities. There is
-- deliberately no foreign key to memories/documents: the item kind is
-- polymorphic. Delete paths remove memberships explicitly, and every read
-- joins the authoritative table so an orphan is invisible, never duplicated.
CREATE TABLE collection_members (
    collection_id TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    item_kind     TEXT NOT NULL CHECK (item_kind IN ('memory', 'document')),
    item_id       TEXT NOT NULL,
    is_primary    INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
    added_at      TEXT NOT NULL,
    PRIMARY KEY (collection_id, item_kind, item_id)
);
CREATE INDEX idx_collection_members_item
    ON collection_members(item_kind, item_id);
-- Collection pages are ordered by recency; the index removes the sort.
CREATE INDEX idx_collection_members_added
    ON collection_members(collection_id, added_at DESC);
-- At most one primary location per knowledge item.
CREATE UNIQUE INDEX idx_collection_members_primary
    ON collection_members(item_kind, item_id) WHERE is_primary = 1;

-- Persistent filter/sort/group configurations. The backend stores the JSON
-- opaquely; the frontend owns its shape and version.
CREATE TABLE saved_views (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    scope       TEXT NOT NULL CHECK (scope IN ('knowledge', 'graph', 'activity')),
    config_json TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_saved_views_scope_name ON saved_views(scope, name);

INSERT INTO spaces (id, name, position, created_at, updated_at)
VALUES (
    'space-default',
    'General',
    0,
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
);

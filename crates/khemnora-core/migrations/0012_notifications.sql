-- KHEMNORA 0.4.3: durable notifications for the desktop Notifications Hub.
--
-- Additive only. Memories, documents, graph, claims, proposals, organization,
-- audit and learning tables stay intact.
--
-- Forward path: v11 -> apply transactionally -> v12.
-- Rollback: restore the pre-migration backup. A v11 binary refuses a v12 vault.

CREATE TABLE notifications (
    id            TEXT PRIMARY KEY,
    category      TEXT NOT NULL,
    event_type    TEXT NOT NULL,
    severity      TEXT NOT NULL CHECK (severity IN ('info','success','warning','error','critical')),
    title         TEXT NOT NULL,
    message       TEXT NOT NULL,
    source        TEXT NOT NULL,
    related_id    TEXT,
    target        TEXT,
    actions_json  TEXT NOT NULL DEFAULT '[]',
    dedup_key     TEXT,
    progress_json TEXT,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    occurrences   INTEGER NOT NULL DEFAULT 1 CHECK (occurrences >= 1),
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    read_at       TEXT,
    dismissed_at  TEXT,
    resolved_at   TEXT,
    expires_at    TEXT
);

-- Inbox order and the unread badge.
CREATE INDEX idx_notifications_created
    ON notifications(created_at DESC, id);
CREATE INDEX idx_notifications_unread
    ON notifications(read_at, dismissed_at)
    WHERE read_at IS NULL AND dismissed_at IS NULL;
CREATE INDEX idx_notifications_severity
    ON notifications(severity, created_at DESC);
CREATE INDEX idx_notifications_category
    ON notifications(category, created_at DESC);
-- One live notification per deduplication key. Dismissing or resolving the
-- row frees the key so a later event can create a fresh entry.
CREATE UNIQUE INDEX idx_notifications_dedup
    ON notifications(dedup_key)
    WHERE dedup_key IS NOT NULL AND dismissed_at IS NULL AND resolved_at IS NULL;

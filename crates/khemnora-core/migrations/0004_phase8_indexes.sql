-- KHEMNORA Phase 8: query indexes for lifecycle scans, bounded retrieval and
-- graph expansion.
--
-- This migration is index-only. It rewrites no row and creates no table, so a
-- rollback is a plain DROP INDEX and every index can be recreated at any time.
-- Existing vaults keep all authoritative data, provenance, revisions and audit
-- history untouched.

-- Active-memory listing and pagination (archived_at IS NULL ORDER BY updated_at).
CREATE INDEX IF NOT EXISTS idx_memories_active_updated
    ON memories(archived_at, updated_at DESC);

-- Filtered listing by kind/verification while excluding archived rows.
CREATE INDEX IF NOT EXISTS idx_memories_kind_archived
    ON memories(kind, archived_at);
CREATE INDEX IF NOT EXISTS idx_memories_verification_archived
    ON memories(verification, archived_at);

-- Temporal validity lookups.
CREATE INDEX IF NOT EXISTS idx_memories_temporal
    ON memories(valid_from, valid_to);

-- Tag filter joins read the tag first, then the memory id.
CREATE INDEX IF NOT EXISTS idx_memory_tags_covering
    ON memory_tags(tag_id, memory_id);

-- Contradiction and supersession scans by link type.
CREATE INDEX IF NOT EXISTS idx_memory_links_type
    ON memory_links(link_type);

-- Relationship provenance lookups from a source memory.
CREATE INDEX IF NOT EXISTS idx_relationships_source_memory
    ON relationships(source_memory_id)
    WHERE source_memory_id IS NOT NULL;

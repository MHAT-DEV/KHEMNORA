use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::backup;
use crate::error::{KhemnoraError, Result};
use crate::migrations::{self, MigrationOutcome, MigrationStatus};
use crate::models::{
    normalize_tags, validate_unit, AuditEntry, Document, Memory, MemoryFilter, MemoryPatch,
    MemoryRevision, MemorySource, NewDocument, NewMemory, Stats,
};
use crate::now_rfc3339;

const MEMORY_COLUMNS: &str = "id, kind, content, abstraction, cue_anchors_json, confidence, \
     verification, importance, valid_from, valid_to, created_at, updated_at, archived_at, \
     revision, metadata_json";

/// Authoritative KHEMNORA storage backed by SQLite.
///
/// One `Store` owns one database connection. Mutating operations run inside
/// transactions and record audit entries plus memory revisions.
pub struct Store {
    pub(crate) conn: Connection,
    /// Database key while the vault is unlocked. It is never serialized or
    /// printed and zeroizes when the store is dropped.
    key: Option<Zeroizing<[u8; 32]>>,
    /// On-disk location, used for pre-migration snapshots. `None` in memory.
    path: Option<PathBuf>,
}

impl Store {
    /// Open (or create) an unencrypted vault database at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        crate::backup::refuse_interrupted_restore(path)?;
        if file_is_encrypted(path)? {
            return Err(KhemnoraError::Permission(format!(
                "vault {} is encrypted; unlock it with its key",
                path.display()
            )));
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn, None, Some(path.to_path_buf()))
    }

    /// Open (or create) an encrypted vault database with a 32-byte key.
    ///
    /// The key is applied before any other statement. A wrong key fails on the
    /// first schema read instead of touching the file.
    pub fn open_with_key(path: &Path, key: &[u8; 32]) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        crate::backup::refuse_interrupted_restore(path)?;
        if path.is_file() && !file_is_encrypted(path)? {
            return Err(KhemnoraError::Invalid(format!(
                "vault {} is not encrypted; refusing to open it with a key",
                path.display()
            )));
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn, Some(key), Some(path.to_path_buf()))
    }

    /// In-memory store for tests and ephemeral work.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn, None, None)
    }

    /// In-memory encrypted store (pages are encrypted in the pager).
    pub fn open_in_memory_with_key(key: &[u8; 32]) -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn, Some(key), None)
    }

    fn from_connection(
        conn: Connection,
        key: Option<&[u8; 32]>,
        path: Option<PathBuf>,
    ) -> Result<Self> {
        if let Some(key) = key {
            configure_encryption(&conn, key)?;
        }
        if let Some(path) = path.as_deref() {
            // Fail closed before any pragma can write to a database that was
            // created by a newer build. An older binary cannot understand the
            // newer schema, so it must not open, mutate or "repair" it.
            let status = migrations::status(&conn)?;
            let latest = migrations::latest_version();
            if status.current_version > latest {
                return Err(KhemnoraError::Invalid(format!(
                    "vault {} uses database schema v{}, but this KHEMNORA build supports up to v{}. \
                     Install the newer KHEMNORA version again, or restore a pre-migration backup \
                     (see `khem recovery status`).",
                    path.display(),
                    status.current_version,
                    latest
                )));
            }
        }
        // journal_mode returns a row; read and discard it.
        let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // A short busy timeout turns a lock conflict into an error. Long
        // maintenance writes and several agent processes need queueing, so the
        // default is longer and can be tuned per deployment.
        let busy_ms = std::env::var("KHEMNORA_BUSY_TIMEOUT_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(15_000)
            .clamp(1_000, 120_000);
        conn.busy_timeout(Duration::from_millis(busy_ms))?;
        Ok(Self {
            conn,
            key: key.map(|key| Zeroizing::new(*key)),
            path,
        })
    }

    /// On-disk location of this vault, if any.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// True when this store was opened with an encryption key.
    pub fn is_encrypted(&self) -> bool {
        self.key.is_some()
    }

    /// The database key, if the store is unlocked. Internal only: it must not
    /// become part of the public API or be persisted.
    pub(crate) fn key(&self) -> Option<&[u8; 32]> {
        self.key.as_deref()
    }

    /// Verify a backup with the same protection this store uses.
    pub fn verify_backup(&self, path: &Path) -> Result<()> {
        match self.key() {
            Some(key) => backup::verify_backup_with_key(path, key),
            None => backup::verify_backup(path),
        }
    }

    /// Re-encrypt the database under a new key (SQLCipher `rekey`).
    pub fn rekey(&mut self, new_key: &[u8; 32]) -> Result<()> {
        if self.key.is_none() {
            return Err(KhemnoraError::Permission(
                "cannot rekey an unencrypted vault".to_string(),
            ));
        }
        let hex = hex::encode(new_key);
        self.conn
            .execute_batch(&format!("PRAGMA rekey = \"x'{hex}'\";"))?;
        self.key = Some(Zeroizing::new(*new_key));
        Ok(())
    }

    /// Start a write transaction with an immediate lock so concurrent writers
    /// queue instead of racing on read-modify-write state (audit chain).
    pub(crate) fn transaction(&mut self) -> Result<rusqlite::Transaction<'_>> {
        Ok(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    /// Apply pending schema migrations and finish any audit-chain backfill.
    ///
    /// Before the first pending migration of an existing on-disk vault, a
    /// verified snapshot is written next to it as
    /// `<database>.pre-migrate-v<from>.bak`. A fresh vault needs no snapshot,
    /// and an existing valid snapshot is reused instead of overwritten.
    pub fn migrate(&mut self) -> Result<MigrationOutcome> {
        let status = migrations::status(&self.conn)?;
        if status.current_version > 0 && !status.pending.is_empty() {
            self.ensure_pre_migration_backup(status.current_version)?;
        }
        let outcome = migrations::apply(&mut self.conn)?;
        // Backfill only when needed, in one immediate transaction so
        // concurrent processes cannot interleave and produce two chains.
        if crate::audit::needs_initialization(&self.conn)? {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::audit::initialize_chain(&tx)?;
            tx.commit()?;
        }
        Ok(outcome)
    }

    /// Current version, latest known version and the migrations still to run.
    pub fn migration_status(&self) -> Result<MigrationStatus> {
        migrations::status(&self.conn)
    }

    fn ensure_pre_migration_backup(&self, from_version: i64) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("khemnora.db");
        let destination = path.with_file_name(format!("{name}.pre-migrate-v{from_version}.bak"));
        if !destination.exists() {
            match self.backup(&destination) {
                Ok(_) => {}
                // Another process won the race; verify its snapshot.
                Err(KhemnoraError::Conflict(_)) if destination.exists() => {}
                Err(error) => return Err(error),
            }
        }
        self.verify_backup(&destination).map_err(|error| {
            KhemnoraError::Invalid(format!(
                "pre-migration snapshot {} is not usable: {error}",
                destination.display()
            ))
        })?;
        let info = backup::inspect_database_with_key(&destination, self.key())?;
        if info.schema_version != from_version {
            return Err(KhemnoraError::Invalid(format!(
                "pre-migration snapshot {} is at schema v{}, not the v{from_version} this \
                 migration starts from; move it aside so a fresh verified snapshot can be taken",
                destination.display(),
                info.schema_version
            )));
        }
        Ok(())
    }

    /// Current schema version stored in the database.
    pub fn schema_version(&self) -> Result<i64> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(0);
        }
        let version: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        Ok(version)
    }

    // ---------------------------------------------------------------- memories

    /// Create a memory record, its tags and its first revision.
    pub fn create_memory(&mut self, new: &NewMemory, actor: &str) -> Result<Memory> {
        let id = Uuid::new_v4().to_string();
        let tx = self.transaction()?;
        let memory = insert_memory_row(&tx, &id, new, actor)?;
        tx.commit()?;
        Ok(memory)
    }

    pub fn get_memory(&self, id: &str) -> Result<Option<Memory>> {
        read_memory(&self.conn, id)
    }

    /// List memories matching `filter`, newest first.
    pub fn list_memories(&self, filter: &MemoryFilter) -> Result<Vec<Memory>> {
        let sql = format!(
            "SELECT {MEMORY_COLUMNS} FROM memories \
             WHERE (:include_archived = 1 OR archived_at IS NULL) \
               AND (:kind IS NULL OR kind = :kind) \
               AND (:verification IS NULL OR verification = :verification) \
               AND (:tag IS NULL OR id IN ( \
                    SELECT mt.memory_id FROM memory_tags mt \
                    JOIN tags t ON t.id = mt.tag_id WHERE t.name = :tag)) \
             ORDER BY updated_at DESC, id \
             LIMIT :limit OFFSET :offset"
        );
        let kind = filter.kind.map(|k| k.as_str());
        let verification = filter.verification.map(|v| v.as_str());
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::named_params! {
                ":include_archived": if filter.include_archived { 1i64 } else { 0i64 },
                ":kind": kind,
                ":verification": verification,
                ":tag": filter.tag.as_deref(),
                ":limit": filter.limit as i64,
                ":offset": filter.offset as i64,
            },
            memory_from_row,
        )?;
        let mut memories = Vec::new();
        for row in rows {
            let mut memory = row?;
            memory.tags = read_tags(&self.conn, &memory.id)?;
            memories.push(memory);
        }
        Ok(memories)
    }

    /// Substring search over content and abstraction (FTS arrives in Phase 3).
    pub fn search_memories(&self, query: &str, limit: usize) -> Result<Vec<Memory>> {
        if query.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "search query cannot be empty".to_string(),
            ));
        }
        let sql = format!(
            "SELECT {MEMORY_COLUMNS} FROM memories \
             WHERE archived_at IS NULL \
               AND (instr(lower(content), lower(:q)) > 0 \
                    OR instr(lower(COALESCE(abstraction, '')), lower(:q)) > 0) \
             ORDER BY updated_at DESC, id LIMIT :limit"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::named_params! { ":q": query.trim(), ":limit": limit as i64 },
            memory_from_row,
        )?;
        let mut memories = Vec::new();
        for row in rows {
            let mut memory = row?;
            memory.tags = read_tags(&self.conn, &memory.id)?;
            memories.push(memory);
        }
        Ok(memories)
    }

    /// Apply a partial update, bumping the revision and storing a snapshot.
    pub fn update_memory(&mut self, id: &str, patch: &MemoryPatch, actor: &str) -> Result<Memory> {
        let tx = self.transaction()?;
        let updated = update_memory_row(&tx, id, patch, actor)?;
        tx.commit()?;
        Ok(updated)
    }

    /// Update only when the stored revision still matches `expected_revision`.
    ///
    /// The check and the write share one immediate transaction, so a
    /// concurrent writer cannot slip between them. This is the optimistic
    /// concurrency primitive used by desktop, CLI and MCP updates.
    pub fn update_memory_checked(
        &mut self,
        id: &str,
        patch: &MemoryPatch,
        expected_revision: i64,
        actor: &str,
    ) -> Result<Memory> {
        let tx = self.transaction()?;
        let current =
            read_memory(&tx, id)?.ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
        if current.revision != expected_revision {
            return Err(KhemnoraError::Conflict(format!(
                "memory {id} is at revision {}, expected {expected_revision}; reload it and retry",
                current.revision
            )));
        }
        let updated = update_memory_row(&tx, id, patch, actor)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn archive_memory(&mut self, id: &str, actor: &str) -> Result<Memory> {
        self.update_memory(
            id,
            &MemoryPatch {
                archive: true,
                ..Default::default()
            },
            actor,
        )
    }

    pub fn restore_memory(&mut self, id: &str, actor: &str) -> Result<Memory> {
        self.update_memory(
            id,
            &MemoryPatch {
                restore: true,
                ..Default::default()
            },
            actor,
        )
    }

    /// Permanently delete a memory (and its revisions). Returns false if absent.
    pub fn delete_memory(&mut self, id: &str, actor: &str) -> Result<bool> {
        let tx = self.transaction()?;
        let exists = read_memory(&tx, id)?.is_some();
        if !exists {
            tx.commit()?;
            return Ok(false);
        }
        // FTS rows have no foreign keys; remove them in the same transaction so
        // a deleted memory can never keep matching searches.
        let has_fts: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'memory_fts')",
            [],
            |row| row.get(0),
        )?;
        if has_fts {
            tx.execute("DELETE FROM memory_fts WHERE memory_id = ?1", [id])?;
        }
        // Organization memberships have no foreign key to the polymorphic
        // knowledge identity; remove them with the item they point at.
        tx.execute(
            "DELETE FROM collection_members WHERE item_kind = 'memory' AND item_id = ?1",
            [id],
        )?;
        tx.execute("DELETE FROM memories WHERE id = ?1", [id])?;
        audit(
            &tx,
            actor,
            "memory.delete",
            "memory",
            Some(id),
            serde_json::json!({}),
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Revision history for a memory, newest first.
    pub fn memory_revisions(&self, id: &str) -> Result<Vec<MemoryRevision>> {
        let mut stmt = self.conn.prepare(
            "SELECT memory_id, revision, change_kind, note, snapshot_json, changed_at \
             FROM memory_revisions WHERE memory_id = ?1 ORDER BY revision DESC",
        )?;
        let rows = stmt.query_map([id], |row| {
            let snapshot_json: String = row.get(4)?;
            Ok(MemoryRevision {
                memory_id: row.get(0)?,
                revision: row.get(1)?,
                change_kind: row.get(2)?,
                note: row.get(3)?,
                snapshot: parse_json(&snapshot_json, 4)?,
                changed_at: row.get(5)?,
            })
        })?;
        let mut revisions = Vec::new();
        for row in rows {
            revisions.push(row?);
        }
        Ok(revisions)
    }

    /// Evidence sources linked to a memory.
    pub fn memory_sources(&self, memory_id: &str) -> Result<Vec<MemorySource>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, memory_id, document_id, locator, quote, created_at \
             FROM memory_sources WHERE memory_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([memory_id], |row| {
            Ok(MemorySource {
                id: row.get(0)?,
                memory_id: row.get(1)?,
                document_id: row.get(2)?,
                locator: row.get(3)?,
                quote: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;
        let mut sources = Vec::new();
        for row in rows {
            sources.push(row?);
        }
        Ok(sources)
    }

    /// Link a memory to a source document (and optional locator/quote).
    pub fn attach_source(
        &mut self,
        memory_id: &str,
        document_id: Option<&str>,
        locator: Option<&str>,
        quote: Option<&str>,
        actor: &str,
    ) -> Result<MemorySource> {
        if self.get_memory(memory_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
        }
        if let Some(document_id) = document_id {
            if self.get_document(document_id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("document {document_id}")));
            }
        }
        let created_at = now_rfc3339();
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO memory_sources (memory_id, document_id, locator, quote, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![memory_id, document_id, locator, quote, created_at],
        )?;
        let id = tx.last_insert_rowid();
        audit(
            &tx,
            actor,
            "memory.source.attach",
            "memory",
            Some(memory_id),
            serde_json::json!({ "source_id": id, "document_id": document_id }),
        )?;
        tx.commit()?;
        Ok(MemorySource {
            id,
            memory_id: memory_id.to_string(),
            document_id: document_id.map(str::to_string),
            locator: locator.map(str::to_string),
            quote: quote.map(str::to_string),
            created_at,
        })
    }

    // --------------------------------------------------------------- documents

    /// Store a raw source document, hashing its content.
    pub fn add_document(&mut self, new: &NewDocument, actor: &str) -> Result<Document> {
        if new.title.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "document title cannot be empty".to_string(),
            ));
        }
        if new.content.is_empty() {
            return Err(KhemnoraError::Invalid(
                "document content cannot be empty".to_string(),
            ));
        }
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let content_hash = sha256_hex(&new.content);
        let metadata = serde_json::to_string(&new.metadata)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO documents (id, title, media_type, origin, content, content_hash, \
             created_at, updated_at, metadata_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
            params![
                id,
                new.title,
                new.media_type,
                new.origin,
                new.content,
                content_hash,
                now,
                metadata,
            ],
        )?;
        audit(
            &tx,
            actor,
            "document.create",
            "document",
            Some(&id),
            serde_json::json!({ "title": new.title, "content_hash": &content_hash }),
        )?;
        tx.commit()?;
        Ok(Document {
            id,
            title: new.title.clone(),
            media_type: new.media_type.clone(),
            origin: new.origin.clone(),
            content: new.content.clone(),
            content_hash,
            created_at: now.clone(),
            updated_at: now,
            metadata: new.metadata.clone(),
        })
    }

    pub fn get_document(&self, id: &str) -> Result<Option<Document>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, media_type, origin, content, content_hash, created_at, \
             updated_at, metadata_json FROM documents WHERE id = ?1",
        )?;
        let document = stmt.query_row([id], document_from_row).optional()?;
        Ok(document)
    }

    pub fn list_documents(&self, limit: usize, offset: usize) -> Result<Vec<Document>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, media_type, origin, content, content_hash, created_at, \
             updated_at, metadata_json FROM documents ORDER BY created_at DESC, id \
             LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map([limit as i64, offset as i64], document_from_row)?;
        let mut documents = Vec::new();
        for row in rows {
            documents.push(row?);
        }
        Ok(documents)
    }

    /// Delete a document. Linked memory sources keep their record with a null document id.
    pub fn delete_document(&mut self, id: &str, actor: &str) -> Result<bool> {
        let tx = self.transaction()?;
        let deleted = tx.execute("DELETE FROM documents WHERE id = ?1", [id])? > 0;
        if deleted {
            audit(
                &tx,
                actor,
                "document.delete",
                "document",
                Some(id),
                serde_json::json!({}),
            )?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    // ----------------------------------------------------------------- reports

    pub fn stats(&self) -> Result<Stats> {
        let memories_total = self.count("SELECT COUNT(*) FROM memories")?;
        let memories_archived =
            self.count("SELECT COUNT(*) FROM memories WHERE archived_at IS NOT NULL")?;
        Ok(Stats {
            memories_total,
            memories_active: memories_total - memories_archived,
            memories_archived,
            documents: self.count("SELECT COUNT(*) FROM documents")?,
            tags: self.count("SELECT COUNT(*) FROM tags")?,
            revisions: self.count("SELECT COUNT(*) FROM memory_revisions")?,
            audit_entries: self.count("SELECT COUNT(*) FROM audit_log")?,
        })
    }

    fn count(&self, sql: &str) -> Result<i64> {
        Ok(self.conn.query_row(sql, [], |row| row.get(0))?)
    }

    /// Most recent audit entries, newest first.
    pub fn audit_entries(&self, limit: usize) -> Result<Vec<AuditEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, at, actor, action, entity_type, entity_id, detail_json \
             FROM audit_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            let detail_json: String = row.get(6)?;
            Ok(AuditEntry {
                id: row.get(0)?,
                at: row.get(1)?,
                actor: row.get(2)?,
                action: row.get(3)?,
                entity_type: row.get(4)?,
                entity_id: row.get(5)?,
                detail: parse_json(&detail_json, 6)?,
            })
        })?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// `PRAGMA quick_check` result; `ok` means the database is readable.
    pub fn quick_check(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA quick_check", [], |row| row.get(0))?)
    }

    /// Fold the WAL back into the database and truncate it.
    ///
    /// Returns `(busy, log_frames, checkpointed_frames)` exactly as SQLite
    /// reports them. A busy result means another reader prevented truncation;
    /// nothing is lost and the call can be retried.
    pub fn checkpoint_wal(&self) -> Result<(i64, i64, i64)> {
        Ok(self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?)
    }

    /// Append an application-level audit event to the hash chain.
    pub fn append_audit(
        &self,
        actor: &str,
        action: &str,
        entity_type: &str,
        entity_id: Option<&str>,
        detail: Value,
    ) -> Result<()> {
        audit(&self.conn, actor, action, entity_type, entity_id, detail)
    }

    /// Append an audit event with explicit client/session/task attribution.
    pub fn append_audit_attributed(
        &self,
        actor: &str,
        action: &str,
        entity_type: &str,
        entity_id: Option<&str>,
        detail: Value,
        attribution: &crate::audit::AuditAttribution,
    ) -> Result<()> {
        audit_attributed(
            &self.conn,
            actor,
            action,
            entity_type,
            entity_id,
            detail,
            attribution,
        )
    }

    /// Current audit chain length.
    pub fn audit_head(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT head_seq FROM audit_chain WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?
            .unwrap_or(0))
    }

    /// Cheap, durable change token used to reconcile views after missed
    /// events. It combines the audit chain head (every write appends an audit
    /// entry), the row counts of user-visible collections, and SQLite's
    /// `data_version` (bumped by commits from other connections, which also
    /// covers derived-index maintenance that does not write audit entries).
    ///
    /// The token is opaque: compare it for equality, never parse it.
    pub fn change_token(&self) -> Result<String> {
        let data_version: i64 = self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        let (sequence, memories, documents, entities, clients): (i64, i64, i64, i64, i64) =
            self.conn.query_row(
                "SELECT \
                   (SELECT COALESCE(head_seq, 0) FROM audit_chain WHERE id = 1), \
                   (SELECT COUNT(*) FROM memories), \
                   (SELECT COUNT(*) FROM documents), \
                   (SELECT COUNT(*) FROM entities), \
                   (SELECT COUNT(*) FROM mcp_clients)",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )?;
        Ok(format!(
            "v{data_version}:a{sequence}:m{memories}:d{documents}:e{entities}:c{clients}"
        ))
    }

    /// Verify the audit hash chain and, when a key is supplied, the external
    /// checkpoint at `checkpoint_path`.
    pub fn verify_audit(
        &self,
        checkpoint_path: Option<&Path>,
        audit_key: Option<&[u8; 32]>,
    ) -> Result<crate::audit::AuditVerification> {
        crate::audit::verify(&self.conn, checkpoint_path, audit_key)
    }

    /// Sign and persist a checkpoint of the current audit head.
    pub fn write_audit_checkpoint(
        &self,
        audit_key: &[u8; 32],
        checkpoint_path: &Path,
    ) -> Result<crate::audit::AuditCheckpoint> {
        crate::audit::write_checkpoint(&self.conn, audit_key, checkpoint_path)
    }

    /// Export the full audit chain as newline-delimited JSON.
    pub fn export_audit(&self, writer: &mut impl std::io::Write) -> Result<u64> {
        crate::audit::export_jsonl(&self.conn, writer)
    }

    /// Consistent database snapshot. Refuses to overwrite an existing file.
    ///
    /// An encrypted vault produces an encrypted backup with the same key.
    pub fn backup(&self, destination: &Path) -> Result<u64> {
        backup::backup_database_keyed(&self.conn, destination, self.key.as_deref())
    }
}

// ------------------------------------------------------------------- helpers

/// True when an existing file does not start with the plain SQLite header.
fn file_is_encrypted(path: &Path) -> Result<bool> {
    use std::io::Read;
    if !path.is_file() {
        return Ok(false);
    }
    let mut header = [0u8; 16];
    let mut file = fs::File::open(path)?;
    let read = file.read(&mut header)?;
    Ok(read == 16 && &header != b"SQLite format 3\0")
}

/// Apply the SQLCipher-compatible cipher settings and key before any read.
///
/// The key arrives as a 32-byte raw key, so SQLCipher skips its passphrase KDF.
/// It is formatted as a blob literal, never concatenated as an unvalidated
/// string: only lowercase hex reaches the SQL text.
pub(crate) fn configure_encryption(conn: &Connection, key: &[u8; 32]) -> Result<()> {
    conn.execute_batch("PRAGMA cipher = 'sqlcipher'; PRAGMA legacy = 4;")?;
    let hex = hex::encode(key);
    conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))?;
    // Force a page read so a wrong key fails here, not halfway through a write.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| {
        row.get::<_, i64>(0)
    })?;
    // Never spill decrypted pages to a temporary file, and clear freed pages.
    let _ = conn.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA cipher_memory_security = ON;");
    Ok(())
}

fn memory_from_row(row: &Row<'_>) -> rusqlite::Result<Memory> {
    let cue_anchors_json: String = row.get(4)?;
    let metadata_json: String = row.get(14)?;
    Ok(Memory {
        id: row.get(0)?,
        kind: parse_enum(row.get::<_, String>(1)?, 1)?,
        content: row.get(2)?,
        abstraction: row.get(3)?,
        cue_anchors: parse_json(&cue_anchors_json, 4)?,
        confidence: row.get(5)?,
        verification: parse_enum(row.get::<_, String>(6)?, 6)?,
        importance: row.get(7)?,
        valid_from: row.get(8)?,
        valid_to: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        archived_at: row.get(12)?,
        revision: row.get(13)?,
        tags: Vec::new(),
        metadata: parse_json(&metadata_json, 14)?,
    })
}

fn document_from_row(row: &Row<'_>) -> rusqlite::Result<Document> {
    let metadata_json: String = row.get(8)?;
    Ok(Document {
        id: row.get(0)?,
        title: row.get(1)?,
        media_type: row.get(2)?,
        origin: row.get(3)?,
        content: row.get(4)?,
        content_hash: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        metadata: parse_json(&metadata_json, 8)?,
    })
}

fn parse_enum<T>(value: String, column: usize) -> rusqlite::Result<T>
where
    T: std::str::FromStr<Err = KhemnoraError>,
{
    value.parse().map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(err),
        )
    })
}

fn parse_json<T>(raw: &str, column: usize) -> rusqlite::Result<T>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_str(raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(err),
        )
    })
}

pub(crate) fn read_memory(conn: &Connection, id: &str) -> Result<Option<Memory>> {
    let sql = format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let memory = stmt.query_row([id], memory_from_row).optional()?;
    match memory {
        Some(mut memory) => {
            memory.tags = read_tags(conn, &memory.id)?;
            Ok(Some(memory))
        }
        None => Ok(None),
    }
}

/// Borrow a BLOB column without copying it out of SQLite.
pub(crate) fn blob_column<'row>(row: &'row Row<'_>, index: usize) -> Result<&'row [u8]> {
    match row.get_ref(index)? {
        rusqlite::types::ValueRef::Blob(blob) => Ok(blob),
        other => Err(KhemnoraError::Invalid(format!(
            "column {index} is not a blob: {other:?}"
        ))),
    }
}

/// Bound on ids per `IN (...)` batch. SQLite builds with the older 999
/// variable limit still accept this comfortably.
const ID_BATCH: usize = 500;

fn id_placeholders(count: usize) -> String {
    (1..=count)
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Batch form of [`read_memory`] for retrieval materialization: one memory
/// query and one tag query per chunk instead of one of each per id.
pub(crate) fn read_memories(
    conn: &Connection,
    ids: &[String],
) -> Result<std::collections::HashMap<String, Memory>> {
    let mut memories = std::collections::HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(ID_BATCH) {
        let sql = format!(
            "SELECT {MEMORY_COLUMNS} FROM memories WHERE id IN ({})",
            id_placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk), memory_from_row)?;
        for row in rows {
            let memory = row?;
            memories.insert(memory.id.clone(), memory);
        }
    }
    for chunk in ids.chunks(ID_BATCH) {
        let sql = format!(
            "SELECT mt.memory_id, t.name FROM tags t JOIN memory_tags mt ON mt.tag_id = t.id \
             WHERE mt.memory_id IN ({}) ORDER BY mt.memory_id, t.name",
            id_placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (memory_id, tag) = row?;
            if let Some(memory) = memories.get_mut(&memory_id) {
                memory.tags.push(tag);
            }
        }
    }
    Ok(memories)
}

/// Batch form of [`Store::memory_sources`], grouped by memory id.
pub(crate) fn memory_sources_for(
    conn: &Connection,
    ids: &[String],
) -> Result<std::collections::HashMap<String, Vec<MemorySource>>> {
    let mut grouped: std::collections::HashMap<String, Vec<MemorySource>> =
        std::collections::HashMap::new();
    for chunk in ids.chunks(ID_BATCH) {
        let sql = format!(
            "SELECT id, memory_id, document_id, locator, quote, created_at \
             FROM memory_sources WHERE memory_id IN ({}) ORDER BY memory_id, id",
            id_placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk), |row| {
            Ok(MemorySource {
                id: row.get(0)?,
                memory_id: row.get(1)?,
                document_id: row.get(2)?,
                locator: row.get(3)?,
                quote: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;
        for row in rows {
            let source = row?;
            grouped
                .entry(source.memory_id.clone())
                .or_default()
                .push(source);
        }
    }
    Ok(grouped)
}

fn read_tags(conn: &Connection, memory_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT t.name FROM tags t JOIN memory_tags mt ON mt.tag_id = t.id \
         WHERE mt.memory_id = ?1 ORDER BY t.name",
    )?;
    let rows = stmt.query_map([memory_id], |row| row.get::<_, String>(0))?;
    let mut tags = Vec::new();
    for row in rows {
        tags.push(row?);
    }
    Ok(tags)
}

pub(crate) fn write_tags(conn: &Connection, memory_id: &str, tags: &[String]) -> Result<()> {
    // Remember this memory's previous tag ids so cleanup stays local to the
    // rows this write can orphan. Scanning every tag on every write is O(vault)
    // and dominated large imports.
    let previous: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT tag_id FROM memory_tags WHERE memory_id = ?1")?;
        let rows = stmt.query_map([memory_id], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<i64>>>()?
    };
    conn.execute("DELETE FROM memory_tags WHERE memory_id = ?1", [memory_id])?;
    let mut current: Vec<i64> = Vec::new();
    for tag in normalize_tags(tags) {
        conn.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [&tag])?;
        let tag_id: i64 = conn.query_row("SELECT id FROM tags WHERE name = ?1", [&tag], |row| {
            row.get(0)
        })?;
        conn.execute(
            "INSERT OR IGNORE INTO memory_tags (memory_id, tag_id) VALUES (?1, ?2)",
            params![memory_id, tag_id],
        )?;
        current.push(tag_id);
    }
    // Drop tags that this write removed and that no memory references now.
    for tag_id in previous {
        if !current.contains(&tag_id) {
            conn.execute(
                "DELETE FROM tags WHERE id = ?1 \
                 AND NOT EXISTS (SELECT 1 FROM memory_tags WHERE tag_id = ?1)",
                [tag_id],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn insert_revision(
    conn: &Connection,
    memory: &Memory,
    change_kind: &str,
    note: Option<&str>,
) -> Result<()> {
    let snapshot = serde_json::to_string(memory)?;
    conn.execute(
        "INSERT INTO memory_revisions (memory_id, revision, change_kind, note, \
         snapshot_json, changed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            memory.id,
            memory.revision,
            change_kind,
            note,
            snapshot,
            memory.updated_at
        ],
    )?;
    Ok(())
}

pub(crate) fn audit(
    conn: &Connection,
    actor: &str,
    action: &str,
    entity_type: &str,
    entity_id: Option<&str>,
    detail: Value,
) -> Result<()> {
    crate::audit::append(
        conn,
        actor,
        action,
        entity_type,
        entity_id,
        detail,
        &crate::audit::AuditAttribution::default(),
    )
}

/// Audit one MCP operation with client, session and task attribution.
pub(crate) fn audit_attributed(
    conn: &Connection,
    actor: &str,
    action: &str,
    entity_type: &str,
    entity_id: Option<&str>,
    detail: Value,
    attribution: &crate::audit::AuditAttribution,
) -> Result<()> {
    crate::audit::append(
        conn,
        actor,
        action,
        entity_type,
        entity_id,
        detail,
        attribution,
    )
}

fn sha256_hex(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    hex::encode(hasher.finalize())
}

fn validate_new_memory(new: &NewMemory) -> Result<()> {
    if new.content.trim().is_empty() {
        return Err(KhemnoraError::Invalid(
            "memory content cannot be empty".to_string(),
        ));
    }
    validate_unit("confidence", new.confidence)?;
    validate_unit("importance", new.importance)?;
    validate_validity(&new.valid_from, &new.valid_to)
}

pub(crate) fn validate_validity(
    valid_from: &Option<String>,
    valid_to: &Option<String>,
) -> Result<()> {
    if let (Some(from), Some(to)) = (valid_from, valid_to) {
        if from > to {
            return Err(KhemnoraError::Invalid(format!(
                "valid_from {from} is after valid_to {to}"
            )));
        }
    }
    Ok(())
}

// ------------------------------------------------------- reusable write steps
// These helpers own the authoritative insert/update SQL so a caller that
// already holds a transaction (agent proposals, consolidation) composes the
// same invariants instead of duplicating them.

/// Insert one memory (with tags, first revision and audit) on `conn`.
pub(crate) fn insert_memory_row(
    conn: &Connection,
    id: &str,
    new: &NewMemory,
    actor: &str,
) -> Result<Memory> {
    validate_new_memory(new)?;
    if id.trim().is_empty() {
        return Err(KhemnoraError::Invalid(
            "memory id cannot be empty".to_string(),
        ));
    }
    let now = now_rfc3339();
    let cue_anchors = serde_json::to_string(&new.cue_anchors)?;
    let metadata = serde_json::to_string(&new.metadata)?;
    conn.execute(
        "INSERT INTO memories (id, kind, content, abstraction, cue_anchors_json, confidence, \
         verification, importance, valid_from, valid_to, created_at, updated_at, revision, \
         metadata_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, 1, ?12)",
        params![
            id,
            new.kind.as_str(),
            new.content,
            new.abstraction,
            cue_anchors,
            new.confidence,
            new.verification.as_str(),
            new.importance,
            new.valid_from,
            new.valid_to,
            now,
            metadata,
        ],
    )?;
    write_tags(conn, id, &new.tags)?;
    let memory = read_memory(conn, id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id} after insert")))?;
    insert_revision(conn, &memory, "create", None)?;
    audit(
        conn,
        actor,
        "memory.create",
        "memory",
        Some(id),
        serde_json::json!({ "kind": memory.kind.as_str() }),
    )?;
    Ok(memory)
}

/// Apply one partial update on `conn`, keeping every existing invariant.
pub(crate) fn update_memory_row(
    conn: &Connection,
    id: &str,
    patch: &MemoryPatch,
    actor: &str,
) -> Result<Memory> {
    if patch.archive && patch.restore {
        return Err(KhemnoraError::Invalid(
            "cannot archive and restore in the same update".to_string(),
        ));
    }
    let mut memory =
        read_memory(conn, id)?.ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
    if patch.is_empty() {
        return Ok(memory);
    }
    let now = now_rfc3339();

    if let Some(content) = &patch.content {
        if content.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "memory content cannot be empty".to_string(),
            ));
        }
        memory.content = content.clone();
    }
    if let Some(abstraction) = &patch.abstraction {
        memory.abstraction = Some(abstraction.clone());
    }
    if let Some(anchors) = &patch.cue_anchors {
        memory.cue_anchors = normalize_tags(anchors);
    }
    if let Some(confidence) = patch.confidence {
        validate_unit("confidence", confidence)?;
        memory.confidence = confidence;
    }
    if let Some(verification) = patch.verification {
        memory.verification = verification;
    }
    if let Some(importance) = patch.importance {
        validate_unit("importance", importance)?;
        memory.importance = importance;
    }
    if let Some(valid_from) = &patch.valid_from {
        memory.valid_from = Some(valid_from.clone());
    }
    if let Some(valid_to) = &patch.valid_to {
        memory.valid_to = Some(valid_to.clone());
    }
    if let Some(metadata) = &patch.metadata {
        memory.metadata = metadata.clone();
    }
    validate_validity(&memory.valid_from, &memory.valid_to)?;

    if patch.archive {
        memory.archived_at = Some(now.clone());
    }
    if patch.restore {
        memory.archived_at = None;
    }
    memory.updated_at = now;
    memory.revision += 1;

    let cue_anchors = serde_json::to_string(&memory.cue_anchors)?;
    let metadata = serde_json::to_string(&memory.metadata)?;
    conn.execute(
        "UPDATE memories SET content = ?1, abstraction = ?2, cue_anchors_json = ?3, \
         confidence = ?4, verification = ?5, importance = ?6, valid_from = ?7, \
         valid_to = ?8, updated_at = ?9, archived_at = ?10, revision = ?11, \
         metadata_json = ?12 WHERE id = ?13",
        params![
            memory.content,
            memory.abstraction,
            cue_anchors,
            memory.confidence,
            memory.verification.as_str(),
            memory.importance,
            memory.valid_from,
            memory.valid_to,
            memory.updated_at,
            memory.archived_at,
            memory.revision,
            metadata,
            id,
        ],
    )?;

    if let Some(tags) = &patch.tags {
        write_tags(conn, id, tags)?;
    }

    let updated = read_memory(conn, id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id} after update")))?;
    let change_kind = if patch.archive {
        "archive"
    } else if patch.restore {
        "restore"
    } else {
        "update"
    };
    insert_revision(conn, &updated, change_kind, patch.change_note.as_deref())?;
    audit(
        conn,
        actor,
        "memory.update",
        "memory",
        Some(id),
        serde_json::json!({ "revision": updated.revision, "change": change_kind }),
    )?;
    Ok(updated)
}

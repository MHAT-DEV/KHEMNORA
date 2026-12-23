//! User-owned knowledge export and validated import.
//!
//! The format is an explicit, versioned JSON document. An export carries
//! memories with their tags, source links (and the documents those sources
//! point at), revision snapshots, entity links and memory links. A full vault
//! backup remains the only complete copy: claims, consolidation history,
//! cognitive state and the audit chain are not part of this portability format.
//!
//! Import is additive. It never edits or deletes an existing memory, never
//! overwrites a document, and refuses a record whose id already exists with
//! different content. The default is all-or-nothing; `skip_invalid` is the
//! explicit partial-recovery mode and every skip is reported.

use std::collections::{BTreeMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::db::{audit, validate_validity, write_tags, Store};
use crate::error::{KhemnoraError, Result};
use crate::models::{Document, Memory, MemoryRevision, MemorySource};
use crate::now_rfc3339;

/// Marker stored in every export.
pub const EXPORT_FORMAT: &str = "khemnora.memory-export";
/// Current format version. A newer version is refused, never guessed.
pub const EXPORT_VERSION: u32 = 1;
/// Maximum memories in one export or import.
pub const MAX_PORTABILITY_MEMORIES: usize = 100_000;
/// Maximum import file size read by the core parser.
pub const MAX_IMPORT_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum skip entries kept in a report; the total is always reported.
pub const MAX_REPORTED_SKIPS: usize = 100;

/// One memory plus everything the portability format supports for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedMemory {
    #[serde(flatten)]
    pub memory: Memory,
    #[serde(default)]
    pub sources: Vec<MemorySource>,
    #[serde(default)]
    pub revisions: Vec<MemoryRevision>,
    #[serde(default)]
    pub entities: Vec<ExportedEntityLink>,
    #[serde(default)]
    pub links: Vec<ExportedMemoryLink>,
}

/// Entity identity attached to a memory. Import resolves it by name and type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedEntityLink {
    pub entity_id: String,
    pub name: String,
    pub entity_type: String,
    pub role: String,
}

/// One directed memory-to-memory link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedMemoryLink {
    pub from_memory_id: String,
    pub to_memory_id: String,
    pub link_type: String,
    pub created_at: String,
}

/// The complete portability document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryExport {
    pub format: String,
    pub version: u32,
    pub exported_at: String,
    /// Schema version of the exporting vault, for diagnostics only.
    pub schema_version: i64,
    #[serde(default)]
    pub documents: Vec<Document>,
    pub memories: Vec<ExportedMemory>,
}

impl MemoryExport {
    /// Parse and check the header before any record is touched.
    pub fn from_json(text: &str) -> Result<Self> {
        check_import_size(text.len() as u64)?;
        let export: MemoryExport = serde_json::from_str(text)
            .map_err(|error| KhemnoraError::Invalid(format!("invalid export JSON: {error}")))?;
        export.check_header()?;
        Ok(export)
    }

    fn check_header(&self) -> Result<()> {
        if self.format != EXPORT_FORMAT {
            return Err(KhemnoraError::Invalid(format!(
                "not a KHEMNORA memory export: format `{}`",
                self.format
            )));
        }
        if self.version != EXPORT_VERSION {
            return Err(KhemnoraError::Invalid(format!(
                "export version {} is not supported by this build (expected {EXPORT_VERSION})",
                self.version
            )));
        }
        check_memory_count(self.memories.len())
    }
}

/// Reject an oversized import before allocating or parsing its records.
fn check_import_size(bytes: u64) -> Result<()> {
    if bytes > MAX_IMPORT_BYTES {
        return Err(KhemnoraError::Invalid(format!(
            "import is larger than the {MAX_IMPORT_BYTES}-byte limit; use a vault backup"
        )));
    }
    Ok(())
}

/// Reject an excessive record count before cloning or writing any record.
fn check_memory_count(count: usize) -> Result<()> {
    if count > MAX_PORTABILITY_MEMORIES {
        return Err(KhemnoraError::Invalid(format!(
            "export has {count} memories, over the {MAX_PORTABILITY_MEMORIES} limit"
        )));
    }
    Ok(())
}

/// One record that could not be imported, with a reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSkip {
    /// Memory id or document id the record belonged to.
    pub record: String,
    pub reason: String,
}

/// What an import did, or would do in a dry run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportReport {
    pub dry_run: bool,
    pub imported_memories: usize,
    pub duplicate_memories: usize,
    pub imported_documents: usize,
    pub reused_documents: usize,
    pub imported_sources: usize,
    pub imported_revisions: usize,
    pub imported_entity_links: usize,
    pub imported_memory_links: usize,
    pub skipped_total: usize,
    pub skipped: Vec<ImportSkip>,
}

impl ImportReport {
    fn skip(&mut self, record: impl Into<String>, reason: impl Into<String>) {
        self.skipped_total += 1;
        if self.skipped.len() < MAX_REPORTED_SKIPS {
            self.skipped.push(ImportSkip {
                record: record.into(),
                reason: reason.into(),
            });
        }
    }

    /// Merge a per-record report only after that record's savepoint committed,
    /// so counts never include work that was rolled back.
    fn absorb(&mut self, other: ImportReport) {
        self.imported_memories += other.imported_memories;
        self.duplicate_memories += other.duplicate_memories;
        self.imported_sources += other.imported_sources;
        self.imported_revisions += other.imported_revisions;
        self.imported_entity_links += other.imported_entity_links;
        self.skipped_total += other.skipped_total;
        for skip in other.skipped {
            if self.skipped.len() < MAX_REPORTED_SKIPS {
                self.skipped.push(skip);
            }
        }
    }
}

/// Import behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// Validate and count, then roll back everything.
    pub dry_run: bool,
    /// Keep valid records when some records are invalid. Every skip is
    /// reported. Without it, one invalid record aborts the whole import.
    pub skip_invalid: bool,
}

fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    hex::encode(digest)
}

fn read_memory(conn: &Connection, id: &str) -> Result<Option<Memory>> {
    conn.query_row(
        "SELECT id, kind, content, abstraction, cue_anchors_json, confidence, verification, \
         importance, valid_from, valid_to, created_at, updated_at, archived_at, revision, \
         metadata_json FROM memories WHERE id = ?1",
        [id],
        memory_from_row,
    )
    .optional()
    .map_err(Into::into)
}

fn memory_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Memory> {
    let kind: String = row.get(1)?;
    let verification: String = row.get(6)?;
    let cue_anchors: String = row.get(4)?;
    let metadata: String = row.get(14)?;
    Ok(Memory {
        id: row.get(0)?,
        kind: kind.parse().map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "unknown memory kind",
                )),
            )
        })?,
        content: row.get(2)?,
        abstraction: row.get(3)?,
        cue_anchors: serde_json::from_str(&cue_anchors).unwrap_or_default(),
        confidence: row.get(5)?,
        verification: verification.parse().map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "unknown verification status",
                )),
            )
        })?,
        importance: row.get(7)?,
        valid_from: row.get(8)?,
        valid_to: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        archived_at: row.get(12)?,
        revision: row.get(13)?,
        tags: Vec::new(),
        metadata: serde_json::from_str(&metadata).unwrap_or(Value::Null),
    })
}

impl Store {
    /// Export active memories (or every memory) with their supported
    /// provenance and graph records.
    ///
    /// Deterministic: memories and every nested list are ordered by id.
    pub fn export_memories(&self, include_archived: bool) -> Result<MemoryExport> {
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE (?1 = 1 OR archived_at IS NULL)",
            [include_archived as i64],
            |row| row.get(0),
        )?;
        if total as usize > MAX_PORTABILITY_MEMORIES {
            return Err(KhemnoraError::Invalid(format!(
                "vault has {total} memories, over the {MAX_PORTABILITY_MEMORIES} export limit; \
                 use a vault backup"
            )));
        }

        let mut stmt = self
            .conn
            .prepare("SELECT id FROM memories WHERE (?1 = 1 OR archived_at IS NULL) ORDER BY id")?;
        let ids: Vec<String> = stmt
            .query_map([include_archived as i64], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        let mut documents: BTreeMap<String, Document> = BTreeMap::new();
        let mut memories = Vec::with_capacity(ids.len());
        for id in ids {
            let mut memory = self
                .get_memory(&id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
            memory.tags.sort();
            let sources = self.memory_sources(&id)?;
            for source in &sources {
                if let Some(document_id) = &source.document_id {
                    if !documents.contains_key(document_id) {
                        if let Some(document) = self.get_document(document_id)? {
                            documents.insert(document_id.clone(), document);
                        }
                    }
                }
            }
            let revisions = self.memory_revisions(&id)?;
            let mut entities = Vec::new();
            {
                let mut stmt = self.conn.prepare(
                    "SELECT me.entity_id, e.name, e.entity_type, me.role \
                     FROM memory_entities me JOIN entities e ON e.id = me.entity_id \
                     WHERE me.memory_id = ?1 ORDER BY me.entity_id, me.role",
                )?;
                let rows = stmt.query_map([&id], |row| {
                    Ok(ExportedEntityLink {
                        entity_id: row.get(0)?,
                        name: row.get(1)?,
                        entity_type: row.get(2)?,
                        role: row.get(3)?,
                    })
                })?;
                for row in rows {
                    entities.push(row?);
                }
            }
            let mut links = Vec::new();
            {
                let mut stmt = self.conn.prepare(
                    "SELECT from_memory_id, to_memory_id, link_type, created_at \
                     FROM memory_links WHERE from_memory_id = ?1 OR to_memory_id = ?1 \
                     ORDER BY from_memory_id, to_memory_id, link_type",
                )?;
                let rows = stmt.query_map([&id], |row| {
                    Ok(ExportedMemoryLink {
                        from_memory_id: row.get(0)?,
                        to_memory_id: row.get(1)?,
                        link_type: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                })?;
                for row in rows {
                    links.push(row?);
                }
            }
            memories.push(ExportedMemory {
                memory,
                sources,
                revisions,
                entities,
                links,
            });
        }

        Ok(MemoryExport {
            format: EXPORT_FORMAT.to_string(),
            version: EXPORT_VERSION,
            exported_at: now_rfc3339(),
            schema_version: crate::migrations::latest_version(),
            documents: documents.into_values().collect(),
            memories,
        })
    }

    /// Validate and import an export.
    ///
    /// Additive only: existing memories and documents are never edited or
    /// deleted. The whole import is one transaction; a dry run rolls it back.
    pub fn import_memories(
        &mut self,
        export: &MemoryExport,
        options: &ImportOptions,
        actor: &str,
    ) -> Result<ImportReport> {
        export.check_header()?;
        let mut report = ImportReport {
            dry_run: options.dry_run,
            ..ImportReport::default()
        };

        // Validate every record before writing anything. Strict mode stops
        // here, with no partial vault.
        let mut seen_memory_ids: HashSet<String> = HashSet::new();
        let mut valid: Vec<&ExportedMemory> = Vec::new();
        for record in &export.memories {
            let problems = validate_record(record, &mut seen_memory_ids);
            if problems.is_empty() {
                valid.push(record);
            } else {
                for problem in problems {
                    report.skip(record.memory.id.clone(), problem);
                }
            }
        }
        if !options.skip_invalid && report.skipped_total > 0 {
            return Err(KhemnoraError::Invalid(format!(
                "import has {} invalid record(s) and nothing was written: {}",
                report.skipped_total,
                report
                    .skipped
                    .first()
                    .map(|skip| format!("{}: {}", skip.record, skip.reason))
                    .unwrap_or_default()
            )));
        }

        let mut tx = self.transaction()?;

        // Documents first: sources reference them. An existing document with
        // the same content is reused; a different document with the same id is
        // never overwritten.
        let mut document_map: BTreeMap<String, String> = BTreeMap::new();
        for document in &export.documents {
            match import_document(&tx, document) {
                Ok((id, created)) => {
                    document_map.insert(document.id.clone(), id);
                    if created {
                        report.imported_documents += 1;
                    } else {
                        report.reused_documents += 1;
                    }
                }
                Err(error) => {
                    if !options.skip_invalid {
                        return Err(error);
                    }
                    report.skip(document.id.clone(), error.to_string());
                }
            }
        }

        for record in &valid {
            let mut savepoint = tx.savepoint()?;
            let mut record_report = ImportReport::default();
            match import_record(&savepoint, record, &document_map, &mut record_report) {
                Ok(()) => {
                    savepoint.commit()?;
                    report.absorb(record_report);
                }
                Err(error) => {
                    savepoint.rollback()?;
                    if !options.skip_invalid {
                        return Err(error);
                    }
                    report.skip(record.memory.id.clone(), error.to_string());
                }
            }
        }

        // Links after every memory exists, so a link may point forward.
        for record in &valid {
            for link in &record.links {
                let both_exist: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM memories WHERE id = ?1) \
                     AND EXISTS(SELECT 1 FROM memories WHERE id = ?2)",
                    params![link.from_memory_id, link.to_memory_id],
                    |row| row.get(0),
                )?;
                if !both_exist {
                    report.skip(
                        format!("{} -> {}", link.from_memory_id, link.to_memory_id),
                        "one endpoint is not in the vault",
                    );
                    continue;
                }
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO memory_links \
                     (from_memory_id, to_memory_id, link_type, created_at) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        link.from_memory_id,
                        link.to_memory_id,
                        link.link_type,
                        link.created_at
                    ],
                )?;
                report.imported_memory_links += inserted;
            }
        }

        audit(
            &tx,
            actor,
            "memory.import",
            "vault",
            None,
            serde_json::json!({
                "format": export.format,
                "version": export.version,
                "dry_run": options.dry_run,
                "imported_memories": report.imported_memories,
                "duplicate_memories": report.duplicate_memories,
                "imported_sources": report.imported_sources,
                "imported_revisions": report.imported_revisions,
                "imported_entity_links": report.imported_entity_links,
                "imported_memory_links": report.imported_memory_links,
                "skipped_total": report.skipped_total,
            }),
        )?;

        if options.dry_run {
            tx.rollback()?;
        } else {
            tx.commit()?;
        }
        Ok(report)
    }
}

/// Pure record validation. It never writes and never normalizes away data.
fn validate_record(record: &ExportedMemory, seen: &mut HashSet<String>) -> Vec<String> {
    let memory = &record.memory;
    let mut problems = Vec::new();
    if memory.id.trim().is_empty() {
        problems.push("memory id is empty".to_string());
    } else if memory.id.len() > 200 {
        problems.push("memory id is longer than 200 bytes".to_string());
    } else if !seen.insert(memory.id.clone()) {
        problems.push("duplicate memory id in the export".to_string());
    }
    if memory.content.trim().is_empty() {
        problems.push("memory content is empty".to_string());
    }
    if !memory.confidence.is_finite() || !(0.0..=1.0).contains(&memory.confidence) {
        problems.push(format!("confidence {} is outside 0..=1", memory.confidence));
    }
    if !memory.importance.is_finite() || !(0.0..=1.0).contains(&memory.importance) {
        problems.push(format!("importance {} is outside 0..=1", memory.importance));
    }
    if let Err(error) = validate_validity(&memory.valid_from, &memory.valid_to) {
        problems.push(error.to_string());
    }
    if memory.revision < 1 {
        problems.push("revision must be at least 1".to_string());
    }
    if memory.created_at.trim().is_empty() || memory.updated_at.trim().is_empty() {
        problems.push("created_at and updated_at are required".to_string());
    }
    for revision in &record.revisions {
        if revision.memory_id != memory.id {
            problems.push(format!(
                "revision {} belongs to another memory",
                revision.revision
            ));
        }
        if revision.revision < 1 {
            problems.push("revision snapshot has a non-positive revision".to_string());
        }
        if revision.changed_at.trim().is_empty() {
            problems.push("revision snapshot has no changed_at".to_string());
        }
    }
    for entity in &record.entities {
        if entity.entity_id.trim().is_empty()
            || entity.name.trim().is_empty()
            || entity.entity_type.trim().is_empty()
            || entity.role.trim().is_empty()
        {
            problems.push("entity link has an empty field".to_string());
        }
    }
    for link in &record.links {
        if link.from_memory_id == link.to_memory_id {
            problems.push("memory link points at itself".to_string());
        }
        if link.link_type.trim().is_empty() {
            problems.push("memory link has no type".to_string());
        }
    }
    problems
}

fn import_document(conn: &Connection, document: &Document) -> Result<(String, bool)> {
    if document.title.trim().is_empty() || document.content.is_empty() {
        return Err(KhemnoraError::Invalid(
            "document needs a title and content".to_string(),
        ));
    }
    let expected_hash = if document.content_hash.is_empty() {
        sha256_hex(&document.content)
    } else {
        document.content_hash.clone()
    };
    if sha256_hex(&document.content) != expected_hash {
        return Err(KhemnoraError::Invalid(format!(
            "document {} content does not match its hash",
            document.id
        )));
    }
    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT id, content_hash FROM documents WHERE id = ?1",
            [&document.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, hash)) = existing {
        if hash == expected_hash {
            return Ok((id, false));
        }
        if let Some(id) = conn
            .query_row(
                "SELECT id FROM documents WHERE content_hash = ?1 ORDER BY id LIMIT 1",
                [&expected_hash],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok((id, false));
        }
        // Same id, different content: import under a fresh id rather than
        // overwriting the user's document.
        let id = uuid::Uuid::new_v4().to_string();
        insert_document(conn, &id, document, &expected_hash)?;
        return Ok((id, true));
    }
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM documents WHERE content_hash = ?1 ORDER BY id LIMIT 1",
            [&expected_hash],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok((id, false));
    }
    insert_document(conn, &document.id, document, &expected_hash)?;
    Ok((document.id.clone(), true))
}

fn insert_document(
    conn: &Connection,
    id: &str,
    document: &Document,
    content_hash: &str,
) -> Result<()> {
    let now = now_rfc3339();
    conn.execute(
        "INSERT INTO documents (id, title, media_type, origin, content, content_hash, \
         created_at, updated_at, metadata_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            document.title,
            document.media_type,
            document.origin,
            document.content,
            content_hash,
            if document.created_at.is_empty() {
                &now
            } else {
                &document.created_at
            },
            if document.updated_at.is_empty() {
                &now
            } else {
                &document.updated_at
            },
            serde_json::to_string(&document.metadata)?,
        ],
    )?;
    Ok(())
}

fn import_record(
    conn: &Connection,
    record: &ExportedMemory,
    document_map: &BTreeMap<String, String>,
    report: &mut ImportReport,
) -> Result<()> {
    let memory = &record.memory;
    match read_memory(conn, &memory.id)? {
        Some(existing) => {
            if existing.kind == memory.kind && existing.content == memory.content {
                report.duplicate_memories += 1;
            } else {
                return Err(KhemnoraError::Conflict(format!(
                    "memory {} already exists with different content",
                    memory.id
                )));
            }
        }
        None => {
            conn.execute(
                "INSERT INTO memories (id, kind, content, abstraction, cue_anchors_json, \
                 confidence, verification, importance, valid_from, valid_to, created_at, \
                 updated_at, archived_at, revision, metadata_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    memory.id,
                    memory.kind.as_str(),
                    memory.content,
                    memory.abstraction,
                    serde_json::to_string(&memory.cue_anchors)?,
                    memory.confidence,
                    memory.verification.as_str(),
                    memory.importance,
                    memory.valid_from,
                    memory.valid_to,
                    memory.created_at,
                    memory.updated_at,
                    memory.archived_at,
                    memory.revision,
                    serde_json::to_string(&memory.metadata)?,
                ],
            )?;
            write_tags(conn, &memory.id, &memory.tags)?;
            report.imported_memories += 1;
        }
    }

    for source in &record.sources {
        let document_id = match &source.document_id {
            Some(id) => match document_map.get(id) {
                Some(mapped) => Some(mapped.clone()),
                None => {
                    report.skip(
                        memory.id.clone(),
                        format!("source document {id} is not in the import or the vault"),
                    );
                    continue;
                }
            },
            None => None,
        };
        let duplicate: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_sources WHERE memory_id = ?1 \
             AND document_id IS ?2 AND locator IS ?3 AND quote IS ?4)",
            params![memory.id, document_id, source.locator, source.quote],
            |row| row.get(0),
        )?;
        if duplicate {
            continue;
        }
        conn.execute(
            "INSERT INTO memory_sources (memory_id, document_id, locator, quote, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                memory.id,
                document_id,
                source.locator,
                source.quote,
                source.created_at
            ],
        )?;
        report.imported_sources += 1;
    }

    for revision in &record.revisions {
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO memory_revisions \
             (memory_id, revision, change_kind, note, snapshot_json, changed_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                memory.id,
                revision.revision,
                revision.change_kind,
                revision.note,
                serde_json::to_string(&revision.snapshot)?,
                revision.changed_at
            ],
        )?;
        report.imported_revisions += inserted;
    }

    for entity in &record.entities {
        let entity_id = resolve_entity(conn, entity)?;
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO memory_entities (memory_id, entity_id, role) \
             VALUES (?1, ?2, ?3)",
            params![memory.id, entity_id, entity.role],
        )?;
        report.imported_entity_links += inserted;
    }
    Ok(())
}

/// Resolve by normalized name and type, then by the exported id, then create.
fn resolve_entity(conn: &Connection, link: &ExportedEntityLink) -> Result<String> {
    let normalized = crate::knowledge::normalize_entity_name(&link.name);
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM entities WHERE normalized_name = ?1 AND entity_type = ?2 \
             AND merged_into IS NULL ORDER BY id LIMIT 1",
            params![normalized, link.entity_type],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM entities WHERE id = ?1 AND merged_into IS NULL",
            [&link.entity_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    let id = if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM entities WHERE id = ?1)",
        [&link.entity_id],
        |row| row.get::<_, bool>(0),
    )? {
        uuid::Uuid::new_v4().to_string()
    } else {
        link.entity_id.clone()
    };
    let now = now_rfc3339();
    conn.execute(
        "INSERT INTO entities (id, name, normalized_name, entity_type, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![id, link.name, normalized, link.entity_type, now],
    )?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_size_and_record_count_limits_are_enforced_before_parsing() {
        assert!(check_import_size(0).is_ok());
        assert!(check_import_size(MAX_IMPORT_BYTES).is_ok());
        let too_large = check_import_size(MAX_IMPORT_BYTES + 1).expect_err("oversized import");
        assert!(too_large.to_string().contains("larger than"));

        assert!(check_memory_count(0).is_ok());
        assert!(check_memory_count(MAX_PORTABILITY_MEMORIES).is_ok());
        let too_many =
            check_memory_count(MAX_PORTABILITY_MEMORIES + 1).expect_err("excessive records");
        assert!(too_many.to_string().contains("over the"));
    }
}

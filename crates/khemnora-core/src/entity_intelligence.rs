//! Entity intelligence: Unicode-aware names, aliases, explained resolution,
//! safe merge proposals and reversible entity merges.
//!
//! Implementation owned by Agent A in Phase 11. Shared contracts live in
//! [`crate::knowledge`]; this module never edits the schema or retrieval code.
//!
//! Design rules:
//! - Names and aliases are stored verbatim. Only matching keys are folded, and
//!   the fold never transliterates or translates.
//! - Similarity produces candidates with reasons, never an automatic merge.
//! - A merge is a reviewed proposal. Applying it keeps the source entity as a
//!   redirect and writes a full snapshot so it can be reversed exactly.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::db::{audit, Store};
use crate::error::{KhemnoraError, Result};
use crate::graph::normalize_entity_type;
use crate::knowledge::{
    append_history_in_tx, jaccard, mark_proposal_applied, mark_proposal_reverted,
    normalize_entity_name, normalized_terms, read_proposal, record_relation_in_tx, round4,
    ConsolidationKind, ConsolidationPreview, ConsolidationProposal, KnowledgeRelationKind,
    KnowledgeSubjectKind, NewConsolidationProposal, NewKnowledgeRelation, ProposalStatus,
};
use crate::models::{validate_unit, Entity};
use crate::now_rfc3339;

/// Maximum number of candidates returned by one explained resolution.
pub const MAX_ENTITY_CANDIDATES: usize = 1000;

// ------------------------------------------------------------------- records

/// One stored alias with its Phase 11 provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityAliasRecord {
    /// Alias text exactly as recorded. It is never transliterated or translated.
    pub alias: String,
    /// Matching key as stored. Phase 11 writes use
    /// [`normalize_entity_name`]; rows created before Phase 11 may carry the
    /// older graph normalization.
    pub normalized: String,
    /// Free-form alias kind, for example `alias`, `legal_name` or `translation`.
    pub kind: String,
    /// Optional BCP-47-ish language label, stored verbatim.
    pub language: Option<String>,
    /// Explicit confidence in `0..=1`.
    pub confidence: f64,
    /// Memory that asserted this alias, when known.
    pub source_memory_id: Option<String>,
    /// When the alias was recorded. Rows written before Phase 11 are `None`.
    pub created_at: Option<String>,
}

/// How a candidate matched a query name.
///
/// The order of the variants is the ranking order: exact primary name beats an
/// exact alias, which beats token overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityMatchKind {
    /// The entity's primary name has the same normalized key.
    ExactName,
    /// One of the entity's aliases has the same normalized key.
    ExactAlias,
    /// Only some normalized terms are shared. This is advisory.
    TokenOverlap,
}

impl EntityMatchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EntityMatchKind::ExactName => "exact_name",
            EntityMatchKind::ExactAlias => "exact_alias",
            EntityMatchKind::TokenOverlap => "token_overlap",
        }
    }

    /// Lower ranks are stronger matches.
    fn rank(self) -> u8 {
        match self {
            EntityMatchKind::ExactName => 0,
            EntityMatchKind::ExactAlias => 1,
            EntityMatchKind::TokenOverlap => 2,
        }
    }
}

/// One explained resolution candidate.
///
/// A candidate is never proof of identity: `reasons` records why it matched
/// and `score` is only comparable inside the same [`EntityMatchKind`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityCandidate {
    pub entity: Entity,
    pub score: f64,
    pub match_kind: EntityMatchKind,
    pub reasons: Vec<String>,
}

/// Explained outcome of entity resolution.
///
/// `Unique` is deliberately not boxed: the enum is returned one value at a
/// time and never stored in bulk, so indirection would only add noise for
/// callers matching on it.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityResolution {
    /// Exactly one exact name or alias match, with no competing exact match.
    Unique(EntityCandidate),
    /// Several plausible entities. The caller must choose; nothing is merged.
    Ambiguous(Vec<EntityCandidate>),
    /// No exact or overlapping candidate.
    None,
}

/// One memory-to-entity link with its confidence and provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryEntityLink {
    pub entity_id: String,
    pub role: String,
    pub confidence: f64,
    pub provenance: Value,
}

/// One consistency problem found in entity relationships.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityValidationIssue {
    /// Stable machine-readable category.
    pub kind: String,
    /// Human-readable explanation with the affected ids.
    pub detail: String,
}

/// One recorded entity merge in `entity_merge_history`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityMergeRecord {
    pub history_id: String,
    /// `None` only for a history row recorded outside a consolidation proposal.
    pub proposal_id: Option<String>,
    pub source_id: String,
    pub target_id: String,
    pub applied_at: String,
    pub reverted_at: Option<String>,
    pub actor: String,
    pub note: Option<String>,
}

/// Result of applying or reverting one entity merge.
///
/// On apply the counters describe what moved. On revert they describe what was
/// restored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityMergeOutcome {
    /// Proposal state after the operation.
    pub proposal: ConsolidationProposal,
    pub history_id: String,
    pub source_id: String,
    pub target_id: String,
    pub aliases_moved: usize,
    pub memory_links_moved: usize,
    pub relationships_moved: usize,
    pub relationships_deduplicated: usize,
    pub claims_repointed: usize,
}

// ---------------------------------------------------------------- snapshots

/// Full entity row, including the Phase 11 redirect columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct EntityRowSnapshot {
    id: String,
    name: String,
    normalized_name: String,
    entity_type: String,
    description: Option<String>,
    created_at: String,
    updated_at: String,
    metadata_json: String,
    merged_into: Option<String>,
    merged_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct AliasSnapshot {
    entity_id: String,
    alias: String,
    normalized_alias: String,
    alias_kind: String,
    language: Option<String>,
    confidence: f64,
    source_memory_id: Option<String>,
    created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MemoryLinkSnapshot {
    memory_id: String,
    entity_id: String,
    role: String,
    confidence: f64,
    provenance_json: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct RelationshipSnapshot {
    id: String,
    from_entity_id: String,
    to_entity_id: String,
    relation_type: String,
    confidence: f64,
    valid_from: Option<String>,
    valid_to: Option<String>,
    source_memory_id: Option<String>,
    created_at: String,
    updated_at: String,
    metadata_json: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ClaimRefSnapshot {
    claim_id: String,
    subject_entity_id: Option<String>,
    object_entity_id: Option<String>,
}

/// Everything needed to reverse one merge exactly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MergeSnapshot {
    source: EntityRowSnapshot,
    target: EntityRowSnapshot,
    source_aliases: Vec<AliasSnapshot>,
    target_aliases: Vec<AliasSnapshot>,
    source_memory_links: Vec<MemoryLinkSnapshot>,
    target_memory_links: Vec<MemoryLinkSnapshot>,
    source_relationships: Vec<RelationshipSnapshot>,
    target_relationships: Vec<RelationshipSnapshot>,
    source_claim_refs: Vec<ClaimRefSnapshot>,
    target_claim_refs: Vec<ClaimRefSnapshot>,
}

impl MergeSnapshot {
    /// Memory ids referenced by rows that will be restored.
    fn memory_references(&self) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        for alias in self.source_aliases.iter().chain(self.target_aliases.iter()) {
            if let Some(memory_id) = &alias.source_memory_id {
                ids.insert(memory_id.clone());
            }
        }
        for link in self
            .source_memory_links
            .iter()
            .chain(self.target_memory_links.iter())
        {
            ids.insert(link.memory_id.clone());
        }
        for relationship in self
            .source_relationships
            .iter()
            .chain(self.target_relationships.iter())
        {
            if let Some(memory_id) = &relationship.source_memory_id {
                ids.insert(memory_id.clone());
            }
        }
        ids
    }
}

// ------------------------------------------------------------------- helpers

/// Normalize a free-form label to lowercase `snake_case`.
///
/// Runs of separators collapse to one underscore, so `"Legal  Name"` and
/// `"legal-name"` both become `legal_name`. Unicode letters are kept.
fn normalize_label(value: &str, default: &str) -> String {
    let mut out = String::new();
    for c in value.trim().to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        default.to_string()
    } else {
        out
    }
}

fn normalize_alias_kind(kind: &str) -> String {
    normalize_label(kind, "alias")
}

fn normalize_role(role: &str) -> String {
    normalize_label(role, "mentioned")
}

fn entity_from_row(row: &Row<'_>) -> rusqlite::Result<Entity> {
    let metadata_json: String = row.get(6)?;
    Ok(Entity {
        id: row.get(0)?,
        name: row.get(1)?,
        entity_type: row.get(2)?,
        description: row.get(3)?,
        aliases: Vec::new(),
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        metadata: serde_json::from_str::<Value>(&metadata_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
    })
}

fn read_entity_row(conn: &Connection, id: &str) -> Result<Option<EntityRowSnapshot>> {
    let row = conn
        .query_row(
            "SELECT id, name, normalized_name, entity_type, description, created_at, \
             updated_at, metadata_json, merged_into, merged_at FROM entities WHERE id = ?1",
            [id],
            |row| {
                Ok(EntityRowSnapshot {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    normalized_name: row.get(2)?,
                    entity_type: row.get(3)?,
                    description: row.get(4)?,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                    metadata_json: row.get(7)?,
                    merged_into: row.get(8)?,
                    merged_at: row.get(9)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

fn read_alias_strings(conn: &Connection, entity_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT alias FROM entity_aliases WHERE entity_id = ?1 ORDER BY normalized_alias, alias",
    )?;
    let rows = stmt.query_map([entity_id], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_aliases_full(conn: &Connection, entity_id: &str) -> Result<Vec<AliasSnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT entity_id, alias, normalized_alias, alias_kind, language, confidence, \
         source_memory_id, created_at FROM entity_aliases WHERE entity_id = ?1 \
         ORDER BY normalized_alias, alias",
    )?;
    let rows = stmt.query_map([entity_id], |row| {
        Ok(AliasSnapshot {
            entity_id: row.get(0)?,
            alias: row.get(1)?,
            normalized_alias: row.get(2)?,
            alias_kind: row.get(3)?,
            language: row.get(4)?,
            confidence: row.get(5)?,
            source_memory_id: row.get(6)?,
            created_at: row.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_memory_links(conn: &Connection, entity_id: &str) -> Result<Vec<MemoryLinkSnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT memory_id, entity_id, role, confidence, provenance_json FROM memory_entities \
         WHERE entity_id = ?1 ORDER BY memory_id, role",
    )?;
    let rows = stmt.query_map([entity_id], |row| {
        Ok(MemoryLinkSnapshot {
            memory_id: row.get(0)?,
            entity_id: row.get(1)?,
            role: row.get(2)?,
            confidence: row.get(3)?,
            provenance_json: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_relationships_for(conn: &Connection, entity_id: &str) -> Result<Vec<RelationshipSnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT id, from_entity_id, to_entity_id, relation_type, confidence, valid_from, \
         valid_to, source_memory_id, created_at, updated_at, metadata_json FROM relationships \
         WHERE from_entity_id = ?1 OR to_entity_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([entity_id], |row| {
        Ok(RelationshipSnapshot {
            id: row.get(0)?,
            from_entity_id: row.get(1)?,
            to_entity_id: row.get(2)?,
            relation_type: row.get(3)?,
            confidence: row.get(4)?,
            valid_from: row.get(5)?,
            valid_to: row.get(6)?,
            source_memory_id: row.get(7)?,
            created_at: row.get(8)?,
            updated_at: row.get(9)?,
            metadata_json: row.get(10)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_claim_refs(conn: &Connection, entity_id: &str) -> Result<Vec<ClaimRefSnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT id, subject_entity_id, object_entity_id FROM claims \
         WHERE subject_entity_id = ?1 OR object_entity_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([entity_id], |row| {
        Ok(ClaimRefSnapshot {
            claim_id: row.get(0)?,
            subject_entity_id: row.get(1)?,
            object_entity_id: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn load_merge_snapshot(
    conn: &Connection,
    source_id: &str,
    target_id: &str,
) -> Result<MergeSnapshot> {
    let source = read_entity_row(conn, source_id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("entity {source_id}")))?;
    let target = read_entity_row(conn, target_id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("entity {target_id}")))?;
    Ok(MergeSnapshot {
        source,
        target,
        source_aliases: read_aliases_full(conn, source_id)?,
        target_aliases: read_aliases_full(conn, target_id)?,
        source_memory_links: read_memory_links(conn, source_id)?,
        target_memory_links: read_memory_links(conn, target_id)?,
        source_relationships: read_relationships_for(conn, source_id)?,
        target_relationships: read_relationships_for(conn, target_id)?,
        source_claim_refs: read_claim_refs(conn, source_id)?,
        target_claim_refs: read_claim_refs(conn, target_id)?,
    })
}

/// Final redirect target of `id`, or `None` when `id` is not merged.
///
/// A cycle is an integrity error, not a silent stop.
fn redirect_target(conn: &Connection, id: &str) -> Result<Option<String>> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM entities WHERE id = ?1)",
        [id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(KhemnoraError::NotFound(format!("entity {id}")));
    }
    let mut current = id.to_string();
    let mut seen = BTreeSet::new();
    seen.insert(current.clone());
    loop {
        let next: Option<String> = conn
            .query_row(
                "SELECT merged_into FROM entities WHERE id = ?1",
                [&current],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        match next {
            Some(next) => {
                if !seen.insert(next.clone()) {
                    return Err(KhemnoraError::Conflict(format!(
                        "entity merge cycle detected at {next}"
                    )));
                }
                current = next;
            }
            None => break,
        }
    }
    if current == id {
        Ok(None)
    } else {
        Ok(Some(current))
    }
}

/// Redirect target per entity (`None` means not merged), plus detected cycles.
type RedirectMap = (BTreeMap<String, Option<String>>, Vec<String>);

/// Redirect targets for every entity, plus detected merge cycles.
fn redirect_map(conn: &Connection) -> Result<RedirectMap> {
    let mut direct: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut stmt = conn.prepare("SELECT id, merged_into FROM entities ORDER BY id")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    for row in rows {
        let (id, merged_into) = row?;
        direct.insert(id, merged_into);
    }

    let mut resolved: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut cycles = Vec::new();
    for id in direct.keys() {
        if resolved.contains_key(id) {
            continue;
        }
        let mut path = Vec::new();
        let mut seen = BTreeSet::new();
        let mut current = id.clone();
        let final_target = loop {
            if let Some(done) = resolved.get(&current) {
                break done.clone();
            }
            if !seen.insert(current.clone()) {
                cycles.push(current.clone());
                break Some(current.clone());
            }
            path.push(current.clone());
            match direct.get(&current).cloned().flatten() {
                Some(next) => current = next,
                None => break Some(current),
            }
        };
        for node in path {
            resolved.insert(node, final_target.clone());
        }
    }
    Ok((resolved, cycles))
}

// --------------------------------------------------------------------- store

impl Store {
    // --------------------------------------------------------------- aliases

    /// Add or upgrade one entity alias and audit the change.
    ///
    /// The alias text and language are stored verbatim; only `normalized` is
    /// folded for matching. Adding an alias that already exists for the entity
    /// upgrades metadata instead of duplicating it:
    /// - a non-default `kind` replaces the default `alias`;
    /// - a language, when supplied, replaces the stored one;
    /// - confidence only increases;
    /// - `source_memory_id`, when supplied, replaces the stored provenance;
    /// - `created_at` keeps the first recorded time.
    ///
    /// Returns `true` when a row was inserted or changed, `false` when the call
    /// was a no-op. Merged entities are redirects: add to their target instead.
    #[allow(clippy::too_many_arguments)]
    pub fn add_entity_alias(
        &mut self,
        entity_id: &str,
        alias: &str,
        kind: &str,
        language: Option<&str>,
        confidence: f64,
        source_memory_id: Option<&str>,
        actor: &str,
    ) -> Result<bool> {
        validate_unit("alias confidence", confidence)?;
        let alias = alias.trim();
        if alias.is_empty() {
            return Err(KhemnoraError::Invalid(
                "entity alias cannot be empty".to_string(),
            ));
        }
        let normalized = normalize_entity_name(alias);
        if normalized.is_empty() {
            return Err(KhemnoraError::Invalid(format!(
                "entity alias `{alias}` has no matchable characters"
            )));
        }
        let kind = normalize_alias_kind(kind);
        let language = language.map(str::trim).filter(|value| !value.is_empty());
        if let Some(memory_id) = source_memory_id {
            if self.get_memory(memory_id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
            }
        }

        let tx = self.transaction()?;
        let entity = read_entity_row(&tx, entity_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {entity_id}")))?;
        if let Some(target) = &entity.merged_into {
            return Err(KhemnoraError::Conflict(format!(
                "entity {entity_id} is merged into {target}; add the alias to the redirect target"
            )));
        }

        let now = now_rfc3339();
        let existing: Option<AliasSnapshot> =
            read_aliases_full(&tx, entity_id)?.into_iter().find(|row| {
                row.normalized_alias == normalized
                    || normalize_entity_name(&row.alias) == normalized
            });

        let changed = match existing {
            Some(row) => {
                let new_kind = if kind != "alias" || row.alias_kind.is_empty() {
                    kind.clone()
                } else {
                    row.alias_kind.clone()
                };
                let new_language = language
                    .map(str::to_string)
                    .or_else(|| row.language.clone());
                let new_confidence = row.confidence.max(confidence);
                let new_source = source_memory_id
                    .map(str::to_string)
                    .or_else(|| row.source_memory_id.clone());
                let new_created = row.created_at.clone().or_else(|| Some(now.clone()));
                let changed = new_kind != row.alias_kind
                    || new_language != row.language
                    || new_confidence != row.confidence
                    || new_source != row.source_memory_id
                    || new_created != row.created_at;
                if changed {
                    tx.execute(
                        "UPDATE entity_aliases SET alias_kind = ?1, language = ?2, \
                         confidence = ?3, source_memory_id = ?4, created_at = ?5 \
                         WHERE entity_id = ?6 AND normalized_alias = ?7",
                        params![
                            new_kind,
                            new_language,
                            new_confidence,
                            new_source,
                            new_created,
                            entity_id,
                            row.normalized_alias,
                        ],
                    )?;
                    audit(
                        &tx,
                        actor,
                        "entity.alias.update",
                        "entity",
                        Some(entity_id),
                        json!({
                            "alias": row.alias,
                            "normalized": row.normalized_alias,
                            "kind": new_kind,
                            "language": new_language,
                            "confidence": new_confidence,
                            "source_memory_id": new_source,
                        }),
                    )?;
                }
                changed
            }
            None => {
                tx.execute(
                    "INSERT INTO entity_aliases (entity_id, alias, normalized_alias, alias_kind, \
                     language, confidence, source_memory_id, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        entity_id,
                        alias,
                        normalized,
                        kind,
                        language,
                        confidence,
                        source_memory_id,
                        now,
                    ],
                )?;
                audit(
                    &tx,
                    actor,
                    "entity.alias.add",
                    "entity",
                    Some(entity_id),
                    json!({
                        "alias": alias,
                        "normalized": normalized,
                        "kind": kind,
                        "language": language,
                        "confidence": confidence,
                        "source_memory_id": source_memory_id,
                    }),
                )?;
                true
            }
        };
        tx.commit()?;
        Ok(changed)
    }

    /// Remove one alias by its normalized matching key and audit the removal.
    ///
    /// Returns `false` when the entity has no such alias.
    pub fn remove_entity_alias(
        &mut self,
        entity_id: &str,
        alias: &str,
        actor: &str,
    ) -> Result<bool> {
        let normalized = normalize_entity_name(alias);
        if normalized.is_empty() {
            return Err(KhemnoraError::Invalid(
                "entity alias cannot be empty".to_string(),
            ));
        }
        let tx = self.transaction()?;
        if read_entity_row(&tx, entity_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("entity {entity_id}")));
        }
        let found = read_aliases_full(&tx, entity_id)?.into_iter().find(|row| {
            row.normalized_alias == normalized || normalize_entity_name(&row.alias) == normalized
        });
        let Some(row) = found else {
            tx.commit()?;
            return Ok(false);
        };
        tx.execute(
            "DELETE FROM entity_aliases WHERE entity_id = ?1 AND normalized_alias = ?2",
            params![entity_id, row.normalized_alias],
        )?;
        audit(
            &tx,
            actor,
            "entity.alias.remove",
            "entity",
            Some(entity_id),
            json!({
                "alias": row.alias,
                "normalized": row.normalized_alias,
                "kind": row.alias_kind,
                "language": row.language,
            }),
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// All aliases of an entity with their Phase 11 metadata, sorted by key.
    ///
    /// Returns an empty list for an unknown entity id.
    pub fn entity_aliases_detailed(&self, entity_id: &str) -> Result<Vec<EntityAliasRecord>> {
        Ok(read_aliases_full(&self.conn, entity_id)?
            .into_iter()
            .map(|row| EntityAliasRecord {
                alias: row.alias,
                normalized: row.normalized_alias,
                kind: row.alias_kind,
                language: row.language,
                confidence: row.confidence,
                source_memory_id: row.source_memory_id,
                created_at: row.created_at,
            })
            .collect())
    }

    // ------------------------------------------------------------ resolution

    /// Rank live entities against `name` with explicit reasons.
    ///
    /// Ranking is exact normalized primary name, then exact normalized alias,
    /// then Jaccard token overlap. Merged entities are skipped: resolve their
    /// redirect target instead. Similarity here is advisory and never merges.
    pub fn resolve_entity_candidates(
        &self,
        name: &str,
        entity_type: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EntityCandidate>> {
        let key = normalize_entity_name(name);
        if key.is_empty() {
            return Err(KhemnoraError::Invalid(
                "entity name cannot be empty".to_string(),
            ));
        }
        let limit = limit.clamp(1, MAX_ENTITY_CANDIDATES);
        let entity_type = entity_type.map(normalize_entity_type);
        let query_terms = normalized_terms(name);

        let mut stmt = self.conn.prepare(
            "SELECT id, name, entity_type, description, created_at, updated_at, metadata_json \
             FROM entities WHERE merged_into IS NULL \
               AND (?1 IS NULL OR entity_type = ?1) ORDER BY created_at, id",
        )?;
        let rows = stmt.query_map(params![entity_type], entity_from_row)?;
        let mut entities = Vec::new();
        for row in rows {
            entities.push(row?);
        }

        let mut candidates = Vec::new();
        for mut entity in entities {
            let aliases = read_alias_strings(&self.conn, &entity.id)?;
            let name_key = normalize_entity_name(&entity.name);
            let alias_keys: Vec<(String, String)> = aliases
                .iter()
                .map(|alias| (alias.clone(), normalize_entity_name(alias)))
                .collect();

            let (score, match_kind, reasons) = if name_key == key {
                (
                    1.0,
                    EntityMatchKind::ExactName,
                    vec![format!("primary name matches `{key}`")],
                )
            } else {
                let matching: Vec<&str> = alias_keys
                    .iter()
                    .filter(|(_, alias_key)| alias_key == &key)
                    .map(|(alias, _)| alias.as_str())
                    .collect();
                if !matching.is_empty() {
                    (
                        0.95,
                        EntityMatchKind::ExactAlias,
                        vec![format!(
                            "alias {} matches `{key}`",
                            matching
                                .iter()
                                .map(|alias| format!("`{alias}`"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )],
                    )
                } else {
                    let mut entity_terms = normalized_terms(&entity.name);
                    for alias in &aliases {
                        entity_terms.extend(normalized_terms(alias));
                    }
                    let overlap = jaccard(&query_terms, &entity_terms);
                    if overlap <= 0.0 {
                        continue;
                    }
                    let shared: Vec<String> =
                        query_terms.intersection(&entity_terms).cloned().collect();
                    (
                        round4(overlap),
                        EntityMatchKind::TokenOverlap,
                        vec![format!(
                            "token overlap {:.4}; shared terms: {}",
                            round4(overlap),
                            shared.join(", ")
                        )],
                    )
                }
            };
            entity.aliases = aliases;
            candidates.push(EntityCandidate {
                entity,
                score,
                match_kind,
                reasons,
            });
        }

        candidates.sort_by(|left, right| {
            left.match_kind
                .rank()
                .cmp(&right.match_kind.rank())
                .then_with(|| {
                    right
                        .score
                        .partial_cmp(&left.score)
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| left.entity.id.cmp(&right.entity.id))
        });
        candidates.truncate(limit);
        Ok(candidates)
    }

    /// Classify a name as uniquely resolved, ambiguous or unknown.
    ///
    /// `Unique` needs exactly one exact name or alias match. Multiple exact
    /// matches, and any result supported only by token overlap, are
    /// `Ambiguous`: similarity never auto-resolves an entity.
    pub fn resolve_entity_explained(
        &self,
        name: &str,
        entity_type: Option<&str>,
    ) -> Result<EntityResolution> {
        let candidates =
            self.resolve_entity_candidates(name, entity_type, MAX_ENTITY_CANDIDATES)?;
        let exact: Vec<&EntityCandidate> = candidates
            .iter()
            .filter(|candidate| candidate.match_kind != EntityMatchKind::TokenOverlap)
            .collect();
        match exact.len() {
            1 => Ok(EntityResolution::Unique(exact[0].clone())),
            0 if candidates.is_empty() => Ok(EntityResolution::None),
            0 => Ok(EntityResolution::Ambiguous(candidates)),
            _ => Ok(EntityResolution::Ambiguous(candidates)),
        }
    }

    // ------------------------------------------------------- memory linking

    /// Link a memory to an entity with confidence and provenance.
    ///
    /// The row is keyed by `(memory_id, entity_id, role)`. A repeated call with
    /// identical confidence and provenance is a no-op (`false`); otherwise the
    /// stored metadata is replaced and the change is audited. Merged entities
    /// are redirects and are rejected.
    pub fn link_memory_entity_explained(
        &mut self,
        memory_id: &str,
        entity_id: &str,
        role: &str,
        confidence: f64,
        provenance: Value,
        actor: &str,
    ) -> Result<bool> {
        validate_unit("link confidence", confidence)?;
        if self.get_memory(memory_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
        }
        let entity = read_entity_row(&self.conn, entity_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {entity_id}")))?;
        if let Some(target) = &entity.merged_into {
            return Err(KhemnoraError::Conflict(format!(
                "entity {entity_id} is merged into {target}; link the redirect target"
            )));
        }
        let role = normalize_role(role);
        let provenance_json = serde_json::to_string(&provenance)?;

        let tx = self.transaction()?;
        let existing: Option<(f64, String)> = tx
            .query_row(
                "SELECT confidence, provenance_json FROM memory_entities \
                 WHERE memory_id = ?1 AND entity_id = ?2 AND role = ?3",
                params![memory_id, entity_id, role],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let changed = match existing {
            Some((stored_confidence, stored_provenance))
                if stored_confidence == confidence && stored_provenance == provenance_json =>
            {
                false
            }
            Some(_) => {
                tx.execute(
                    "UPDATE memory_entities SET confidence = ?1, provenance_json = ?2 \
                     WHERE memory_id = ?3 AND entity_id = ?4 AND role = ?5",
                    params![confidence, provenance_json, memory_id, entity_id, role],
                )?;
                true
            }
            None => {
                tx.execute(
                    "INSERT INTO memory_entities (memory_id, entity_id, role, confidence, \
                     provenance_json) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![memory_id, entity_id, role, confidence, provenance_json],
                )?;
                true
            }
        };
        if changed {
            audit(
                &tx,
                actor,
                "memory.entity.link_explained",
                "memory",
                Some(memory_id),
                json!({
                    "entity_id": entity_id,
                    "role": role,
                    "confidence": confidence,
                    "provenance": provenance,
                }),
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Memory-to-entity links of one memory, including provenance.
    pub fn memory_entity_links(&self, memory_id: &str) -> Result<Vec<MemoryEntityLink>> {
        let mut stmt = self.conn.prepare(
            "SELECT entity_id, role, confidence, provenance_json FROM memory_entities \
             WHERE memory_id = ?1 ORDER BY role, entity_id",
        )?;
        let rows = stmt.query_map([memory_id], |row| {
            let provenance_json: String = row.get(3)?;
            Ok(MemoryEntityLink {
                entity_id: row.get(0)?,
                role: row.get(1)?,
                confidence: row.get(2)?,
                provenance: serde_json::from_str(&provenance_json).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ------------------------------------------------------------ validation

    /// Read-only consistency scan of entity relationships.
    ///
    /// Reports, in this order: merge cycles, relationships pointing at merged
    /// entities, self relationships after redirect, duplicate semantic
    /// relationships after redirect, invalid validity windows, aliases that
    /// collide with another entity's primary name, and memory links pointing at
    /// merged entities.
    pub fn validate_entity_relationships(&self) -> Result<Vec<EntityValidationIssue>> {
        let mut issues = Vec::new();
        let (redirects, cycles) = redirect_map(&self.conn)?;
        for cycle in cycles {
            issues.push(EntityValidationIssue {
                kind: "merge_cycle".to_string(),
                detail: format!("entity merge cycle involves {cycle}"),
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT id, from_entity_id, to_entity_id, relation_type, valid_from, valid_to \
             FROM relationships ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut relationship_rows = Vec::new();
        for row in rows {
            relationship_rows.push(row?);
        }

        for (id, from, to, _, _, _) in &relationship_rows {
            if redirects.get(from).cloned().flatten().is_some()
                || redirects.get(to).cloned().flatten().is_some()
            {
                issues.push(EntityValidationIssue {
                    kind: "relationship_to_merged_entity".to_string(),
                    detail: format!("relationship {id} points at a merged entity ({from} -> {to})"),
                });
            }
        }

        let mut semantic_counts: BTreeMap<(String, String, String), i64> = BTreeMap::new();
        for (id, from, to, relation_type, valid_from, valid_to) in &relationship_rows {
            let resolved_from = redirects
                .get(from)
                .cloned()
                .flatten()
                .unwrap_or_else(|| from.clone());
            let resolved_to = redirects
                .get(to)
                .cloned()
                .flatten()
                .unwrap_or_else(|| to.clone());
            if resolved_from == resolved_to {
                issues.push(EntityValidationIssue {
                    kind: "self_relationship_after_redirect".to_string(),
                    detail: format!(
                        "relationship {id} ({from} -> {to}) connects one entity to itself \
                         after redirect to {resolved_from}"
                    ),
                });
            }
            *semantic_counts
                .entry((resolved_from, resolved_to, relation_type.clone()))
                .or_insert(0) += 1;
            if let (Some(from), Some(to)) = (valid_from, valid_to) {
                if from > to {
                    issues.push(EntityValidationIssue {
                        kind: "invalid_validity".to_string(),
                        detail: format!(
                            "relationship {id} has valid_from {from} after valid_to {to}"
                        ),
                    });
                }
            }
        }
        for ((from, to, relation_type), count) in semantic_counts {
            if count > 1 {
                issues.push(EntityValidationIssue {
                    kind: "duplicate_relationship".to_string(),
                    detail: format!(
                        "{count} relationships collapse to {from} -[{relation_type}]-> {to}"
                    ),
                });
            }
        }

        let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut name_stmt = self
            .conn
            .prepare("SELECT id, name FROM entities ORDER BY id")?;
        let name_rows = name_stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in name_rows {
            let (id, name) = row?;
            names
                .entry(normalize_entity_name(&name))
                .or_default()
                .insert(id);
        }
        let mut alias_stmt = self
            .conn
            .prepare("SELECT entity_id, alias FROM entity_aliases ORDER BY entity_id, alias")?;
        let alias_rows = alias_stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut reported: BTreeSet<String> = BTreeSet::new();
        for row in alias_rows {
            let (entity_id, alias) = row?;
            let key = normalize_entity_name(&alias);
            if key.is_empty() {
                continue;
            }
            if let Some(owners) = names.get(&key) {
                for owner in owners {
                    if owner == &entity_id {
                        continue;
                    }
                    let detail = format!(
                        "alias `{alias}` of entity {entity_id} is also the name of entity {owner}"
                    );
                    if reported.insert(detail.clone()) {
                        issues.push(EntityValidationIssue {
                            kind: "alias_collides_with_name".to_string(),
                            detail,
                        });
                    }
                }
            }
        }

        let mut memory_stmt = self.conn.prepare(
            "SELECT me.memory_id, me.entity_id FROM memory_entities me \
             JOIN entities e ON e.id = me.entity_id \
             WHERE e.merged_into IS NOT NULL ORDER BY me.memory_id, me.entity_id",
        )?;
        let memory_rows = memory_stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in memory_rows {
            let (memory_id, entity_id) = row?;
            issues.push(EntityValidationIssue {
                kind: "memory_link_to_merged_entity".to_string(),
                detail: format!("memory {memory_id} links to merged entity {entity_id}"),
            });
        }

        Ok(issues)
    }

    // ---------------------------------------------------------------- merges

    /// Describe what merging `source_id` into `target_id` would change.
    ///
    /// Rejects the same id, missing entities and entities that are already
    /// merged. A different `entity_type` is recorded as a conflict and makes
    /// the preview non-reversible; the preview is still returned so a reviewer
    /// can see why.
    pub fn preview_entity_merge(
        &self,
        source_id: &str,
        target_id: &str,
    ) -> Result<ConsolidationPreview> {
        if source_id == target_id {
            return Err(KhemnoraError::Invalid(
                "an entity cannot be merged into itself".to_string(),
            ));
        }
        let source = read_entity_row(&self.conn, source_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {source_id}")))?;
        let target = read_entity_row(&self.conn, target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {target_id}")))?;
        if let Some(into) = &source.merged_into {
            return Err(KhemnoraError::Conflict(format!(
                "source entity {source_id} is already merged into {into}"
            )));
        }
        if let Some(into) = &target.merged_into {
            return Err(KhemnoraError::Conflict(format!(
                "target entity {target_id} is already merged into {into}"
            )));
        }

        let aliases = read_aliases_full(&self.conn, source_id)?;
        let memory_links = read_memory_links(&self.conn, source_id)?;
        let relationships = read_relationships_for(&self.conn, source_id)?;
        let claim_refs = read_claim_refs(&self.conn, source_id)?;
        let target_relationships = read_relationships_for(&self.conn, target_id)?;
        let target_triples: BTreeSet<(String, String, String)> = target_relationships
            .iter()
            .map(|row| {
                (
                    row.from_entity_id.clone(),
                    row.to_entity_id.clone(),
                    row.relation_type.clone(),
                )
            })
            .collect();
        let mut projected_triples = target_triples;
        let mut self_relationships = 0usize;
        let mut duplicate_relationships = 0usize;
        let mut moved_relationships = 0usize;
        for relationship in &relationships {
            let from = if relationship.from_entity_id == source_id {
                target_id.to_string()
            } else {
                relationship.from_entity_id.clone()
            };
            let to = if relationship.to_entity_id == source_id {
                target_id.to_string()
            } else {
                relationship.to_entity_id.clone()
            };
            if from == to {
                self_relationships += 1;
            } else if projected_triples.insert((from, to, relationship.relation_type.clone())) {
                moved_relationships += 1;
            } else {
                duplicate_relationships += 1;
            }
        }

        let mut conflicts = Vec::new();
        if source.entity_type != target.entity_type {
            conflicts.push(format!(
                "entity types differ: source is `{}`, target is `{}`",
                source.entity_type, target.entity_type
            ));
        }

        let mut effects = vec![
            format!(
                "move {} alias(es) from {source_id} to {target_id}",
                aliases.len()
            ),
            format!(
                "repoint {} memory link(s) from {source_id} to {target_id}",
                memory_links.len()
            ),
            format!(
                "repoint {moved_relationships} relationship(s); drop {self_relationships} \
                 self relationship(s) and {duplicate_relationships} duplicate(s)"
            ),
            format!(
                "repoint {} claim reference(s) from {source_id} to {target_id}",
                claim_refs.len()
            ),
            format!("keep {source_id} as a redirect (merged_into = {target_id})"),
        ];
        if !aliases.is_empty() && !conflicts.is_empty() {
            effects.push(
                "aliases stay readable even though the preview reports conflicts".to_string(),
            );
        }
        let preserved = vec![
            format!("source entity row {source_id} is kept, never deleted"),
            format!("target entity {target_id} keeps its name and type"),
            "a full before/after snapshot is written to entity_merge_history".to_string(),
            "consolidation_history and the audit log record the apply".to_string(),
            "the merge can be reverted exactly while the snapshot still matches".to_string(),
        ];

        Ok(ConsolidationPreview {
            kind: ConsolidationKind::EntityMerge,
            target_id: target_id.to_string(),
            member_ids: vec![source_id.to_string()],
            effects,
            preserved,
            reversible: conflicts.is_empty(),
            conflicts,
        })
    }

    /// Record a reviewed merge proposal. Nothing is merged by this call.
    ///
    /// The preview is stored verbatim, including conflicts: a proposal with a
    /// type mismatch can be inspected and rejected, but [`Store::apply_entity_merge`]
    /// refuses to apply it. This method never approves its own proposal.
    pub fn propose_entity_merge(
        &mut self,
        source_id: &str,
        target_id: &str,
        rationale: &str,
        actor: &str,
    ) -> Result<ConsolidationProposal> {
        let preview = self.preview_entity_merge(source_id, target_id)?;
        let rationale = rationale.trim();
        let new = NewConsolidationProposal {
            kind: ConsolidationKind::EntityMerge,
            target_kind: KnowledgeSubjectKind::Entity,
            target_id: target_id.to_string(),
            member_ids: vec![source_id.to_string()],
            rationale: if rationale.is_empty() {
                None
            } else {
                Some(rationale.to_string())
            },
            preview: serde_json::to_value(&preview)?,
            requested_by: actor.to_string(),
        };
        self.create_consolidation_proposal(&new)
    }

    /// Apply an approved entity merge in one immediate transaction.
    ///
    /// The caller must review and approve the proposal first. The source entity
    /// is kept as a redirect: aliases, memory links, relationship endpoints and
    /// claim references move to the target, self relationships and duplicate
    /// `(from, to, type)` rows are removed, and a complete snapshot is written
    /// before the proposal is marked applied.
    pub fn apply_entity_merge(
        &mut self,
        proposal_id: &str,
        actor: &str,
    ) -> Result<EntityMergeOutcome> {
        let tx = self.transaction()?;
        let proposal = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        if proposal.kind != ConsolidationKind::EntityMerge
            || proposal.target_kind != KnowledgeSubjectKind::Entity
            || proposal.member_ids.len() != 1
        {
            return Err(KhemnoraError::Invalid(format!(
                "proposal {proposal_id} is not a single-source entity merge"
            )));
        }
        if proposal.status != ProposalStatus::Approved {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {proposal_id} is {}, not approved",
                proposal.status.as_str()
            )));
        }
        let source_id = proposal.member_ids[0].clone();
        let target_id = proposal.target_id.clone();
        if source_id == target_id {
            return Err(KhemnoraError::Invalid(
                "an entity cannot be merged into itself".to_string(),
            ));
        }
        let source = read_entity_row(&tx, &source_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {source_id}")))?;
        let target = read_entity_row(&tx, &target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {target_id}")))?;
        if let Some(into) = &source.merged_into {
            return Err(KhemnoraError::Conflict(format!(
                "source entity {source_id} is already merged into {into}"
            )));
        }
        if let Some(into) = &target.merged_into {
            return Err(KhemnoraError::Conflict(format!(
                "target entity {target_id} is already merged into {into}"
            )));
        }
        if source.entity_type != target.entity_type {
            return Err(KhemnoraError::Conflict(format!(
                "entity types differ: source is `{}`, target is `{}`",
                source.entity_type, target.entity_type
            )));
        }

        let snapshot = load_merge_snapshot(&tx, &source_id, &target_id)?;
        let now = now_rfc3339();

        let mut aliases_moved = 0usize;
        for alias in &snapshot.source_aliases {
            tx.execute(
                "INSERT OR IGNORE INTO entity_aliases (entity_id, alias, normalized_alias, \
                 alias_kind, language, confidence, source_memory_id, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    target_id,
                    alias.alias,
                    alias.normalized_alias,
                    alias.alias_kind,
                    alias.language,
                    alias.confidence,
                    alias.source_memory_id,
                    alias.created_at,
                ],
            )?;
            aliases_moved += 1;
        }
        tx.execute(
            "DELETE FROM entity_aliases WHERE entity_id = ?1",
            [&source_id],
        )?;

        let mut memory_links_moved = 0usize;
        for link in &snapshot.source_memory_links {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM memory_entities \
                 WHERE memory_id = ?1 AND entity_id = ?2 AND role = ?3)",
                params![link.memory_id, target_id, link.role],
                |row| row.get(0),
            )?;
            if exists {
                tx.execute(
                    "DELETE FROM memory_entities \
                     WHERE memory_id = ?1 AND entity_id = ?2 AND role = ?3",
                    params![link.memory_id, source_id, link.role],
                )?;
            } else {
                tx.execute(
                    "UPDATE memory_entities SET entity_id = ?1 \
                     WHERE memory_id = ?2 AND entity_id = ?3 AND role = ?4",
                    params![target_id, link.memory_id, source_id, link.role],
                )?;
                memory_links_moved += 1;
            }
        }

        let mut relationships_moved = 0usize;
        let mut relationships_deduplicated = 0usize;
        for relationship in &snapshot.source_relationships {
            let from = if relationship.from_entity_id == source_id {
                target_id.clone()
            } else {
                relationship.from_entity_id.clone()
            };
            let to = if relationship.to_entity_id == source_id {
                target_id.clone()
            } else {
                relationship.to_entity_id.clone()
            };
            if from == to {
                tx.execute(
                    "DELETE FROM relationships WHERE id = ?1",
                    [&relationship.id],
                )?;
                relationships_deduplicated += 1;
                continue;
            }
            let duplicate: Option<String> = tx
                .query_row(
                    "SELECT id FROM relationships WHERE from_entity_id = ?1 \
                     AND to_entity_id = ?2 AND relation_type = ?3 AND id <> ?4",
                    params![from, to, relationship.relation_type, relationship.id],
                    |row| row.get(0),
                )
                .optional()?;
            if duplicate.is_some() {
                tx.execute(
                    "DELETE FROM relationships WHERE id = ?1",
                    [&relationship.id],
                )?;
                relationships_deduplicated += 1;
            } else {
                tx.execute(
                    "UPDATE relationships SET from_entity_id = ?1, to_entity_id = ?2 WHERE id = ?3",
                    params![from, to, relationship.id],
                )?;
                relationships_moved += 1;
            }
        }

        let subject_changed = tx.execute(
            "UPDATE claims SET subject_entity_id = ?1, updated_at = ?2 WHERE subject_entity_id = ?3",
            params![target_id, now, source_id],
        )?;
        let object_changed = tx.execute(
            "UPDATE claims SET object_entity_id = ?1, updated_at = ?2 WHERE object_entity_id = ?3",
            params![target_id, now, source_id],
        )?;
        let claims_repointed = subject_changed + object_changed;

        tx.execute(
            "UPDATE entities SET merged_into = ?1, merged_at = ?2, updated_at = ?2 WHERE id = ?3",
            params![target_id, now, source_id],
        )?;

        let history_id = Uuid::new_v4().to_string();
        let snapshot_json = serde_json::to_string(&snapshot)?;
        tx.execute(
            "INSERT INTO entity_merge_history (id, proposal_id, source_id, target_id, \
             snapshot_json, note, actor, applied_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                history_id,
                proposal_id,
                source_id,
                target_id,
                snapshot_json,
                proposal.rationale,
                actor,
                now,
            ],
        )?;
        mark_proposal_applied(&tx, proposal_id, &now)?;

        let before = serde_json::to_value(&snapshot)?;
        let after = json!({
            "source_id": source_id,
            "target_id": target_id,
            "history_id": history_id,
            "aliases_moved": aliases_moved,
            "memory_links_moved": memory_links_moved,
            "relationships_moved": relationships_moved,
            "relationships_deduplicated": relationships_deduplicated,
            "claims_repointed": claims_repointed,
        });
        append_history_in_tx(
            &tx,
            proposal_id,
            "entity_merge",
            &before,
            &after,
            actor,
            &now,
        )?;
        record_relation_in_tx(
            &tx,
            &NewKnowledgeRelation::new(
                KnowledgeSubjectKind::Entity,
                &source_id,
                KnowledgeSubjectKind::Entity,
                &target_id,
                KnowledgeRelationKind::Related,
                1.0,
            )
            .with_reasons(vec![
                "entity merge applied: the source is kept as a redirect".to_string(),
                format!("proposal {proposal_id}"),
            ]),
        )?;
        audit(
            &tx,
            actor,
            "entity.merge.apply",
            "entity",
            Some(&source_id),
            json!({
                "proposal_id": proposal_id,
                "target_id": target_id,
                "history_id": history_id,
                "aliases_moved": aliases_moved,
                "memory_links_moved": memory_links_moved,
                "relationships_moved": relationships_moved,
                "relationships_deduplicated": relationships_deduplicated,
                "claims_repointed": claims_repointed,
            }),
        )?;
        let applied = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        tx.commit()?;

        Ok(EntityMergeOutcome {
            proposal: applied,
            history_id,
            source_id,
            target_id,
            aliases_moved,
            memory_links_moved,
            relationships_moved,
            relationships_deduplicated,
            claims_repointed,
        })
    }

    /// Reverse an applied entity merge from its recorded snapshot.
    ///
    /// Refused without changing anything when the source is no longer merged
    /// into the recorded target, when the target was itself merged, or when
    /// new aliases, memory links, relationships or claims referencing the
    /// target appeared after the merge.
    pub fn revert_entity_merge(
        &mut self,
        proposal_id: &str,
        actor: &str,
    ) -> Result<EntityMergeOutcome> {
        let tx = self.transaction()?;
        let proposal = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        if proposal.kind != ConsolidationKind::EntityMerge
            || proposal.target_kind != KnowledgeSubjectKind::Entity
        {
            return Err(KhemnoraError::Invalid(format!(
                "proposal {proposal_id} is not an entity merge"
            )));
        }
        if proposal.status != ProposalStatus::Applied {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {proposal_id} is {}, not applied",
                proposal.status.as_str()
            )));
        }
        let history: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT id, source_id, target_id, snapshot_json FROM entity_merge_history \
                 WHERE proposal_id = ?1 AND reverted_at IS NULL \
                 ORDER BY applied_at DESC, id DESC LIMIT 1",
                [proposal_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let (history_id, source_id, target_id, snapshot_json) = history.ok_or_else(|| {
            KhemnoraError::Conflict(format!(
                "proposal {proposal_id} has no applied merge history to revert"
            ))
        })?;
        let snapshot: MergeSnapshot = serde_json::from_str(&snapshot_json)?;
        if snapshot.source.id != source_id || snapshot.target.id != target_id {
            return Err(KhemnoraError::Conflict(format!(
                "merge history {history_id} does not match its proposal entities"
            )));
        }

        let current_source = read_entity_row(&tx, &source_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {source_id}")))?;
        if current_source.merged_into.as_deref() != Some(target_id.as_str()) {
            return Err(KhemnoraError::Conflict(format!(
                "entity {source_id} is no longer merged into {target_id}"
            )));
        }
        let current_target = read_entity_row(&tx, &target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {target_id}")))?;
        if let Some(into) = &current_target.merged_into {
            return Err(KhemnoraError::Conflict(format!(
                "target entity {target_id} was itself merged into {into}"
            )));
        }

        ensure_revertible(&tx, &snapshot)?;

        let current_relationship_ids: BTreeSet<String> = read_relationships_for(&tx, &source_id)?
            .into_iter()
            .chain(read_relationships_for(&tx, &target_id)?)
            .map(|row| row.id)
            .collect();
        let relationships_deduplicated = snapshot
            .source_relationships
            .iter()
            .filter(|row| !current_relationship_ids.contains(&row.id))
            .count();

        let now = now_rfc3339();
        let counts = restore_snapshot(&tx, &snapshot, &now)?;
        let restored_relationships = counts
            .relationships
            .saturating_sub(relationships_deduplicated);
        tx.execute(
            "UPDATE entity_merge_history SET reverted_at = ?1 WHERE id = ?2",
            params![now, history_id],
        )?;
        mark_proposal_reverted(&tx, proposal_id, &now)?;

        let before = json!({
            "source_id": source_id,
            "target_id": target_id,
            "history_id": history_id,
        });
        let after = json!({
            "restored_aliases": counts.aliases,
            "restored_memory_links": counts.memory_links,
            "restored_relationships": restored_relationships,
            "restored_deduplicated_relationships": relationships_deduplicated,
            "restored_claim_references": counts.claims,
        });
        append_history_in_tx(
            &tx,
            proposal_id,
            "entity_merge_revert",
            &before,
            &after,
            actor,
            &now,
        )?;
        audit(
            &tx,
            actor,
            "entity.merge.revert",
            "entity",
            Some(&source_id),
            json!({
                "proposal_id": proposal_id,
                "target_id": target_id,
                "history_id": history_id,
                "restored_aliases": counts.aliases,
                "restored_memory_links": counts.memory_links,
                "restored_relationships": restored_relationships,
                "restored_deduplicated_relationships": relationships_deduplicated,
                "restored_claim_references": counts.claims,
            }),
        )?;
        let reverted = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        tx.commit()?;

        Ok(EntityMergeOutcome {
            proposal: reverted,
            history_id,
            source_id,
            target_id,
            aliases_moved: counts.aliases,
            memory_links_moved: counts.memory_links,
            relationships_moved: restored_relationships,
            relationships_deduplicated,
            claims_repointed: counts.claims,
        })
    }

    /// Merge history where `entity_id` was the source or the target, newest first.
    pub fn entity_merge_history(&self, entity_id: &str) -> Result<Vec<EntityMergeRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, proposal_id, source_id, target_id, applied_at, reverted_at, actor, note \
             FROM entity_merge_history WHERE source_id = ?1 OR target_id = ?1 \
             ORDER BY applied_at DESC, id",
        )?;
        let rows = stmt.query_map([entity_id], |row| {
            Ok(EntityMergeRecord {
                history_id: row.get(0)?,
                proposal_id: row.get(1)?,
                source_id: row.get(2)?,
                target_id: row.get(3)?,
                applied_at: row.get(4)?,
                reverted_at: row.get(5)?,
                actor: row.get(6)?,
                note: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Final merge target of `id`, or `None` when it is not merged.
    ///
    /// Follows `merged_into` transitively. A cycle returns a conflict error.
    pub fn entity_redirect_target(&self, id: &str) -> Result<Option<String>> {
        redirect_target(&self.conn, id)
    }
}

// ------------------------------------------------------------- restore logic

struct RestoredCounts {
    aliases: usize,
    memory_links: usize,
    relationships: usize,
    claims: usize,
}

/// Refuse a reversal that would overwrite state created after the merge.
fn ensure_revertible(conn: &Connection, snapshot: &MergeSnapshot) -> Result<()> {
    let source_id = &snapshot.source.id;
    let target_id = &snapshot.target.id;

    for memory_id in snapshot.memory_references() {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memories WHERE id = ?1)",
            [&memory_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(KhemnoraError::Conflict(format!(
                "memory {memory_id} referenced by the merge snapshot was deleted; \
                 reversal would not be exact"
            )));
        }
    }

    let mut expected_target_aliases: BTreeSet<String> = snapshot
        .target_aliases
        .iter()
        .map(|row| row.normalized_alias.clone())
        .collect();
    expected_target_aliases.extend(
        snapshot
            .source_aliases
            .iter()
            .map(|row| row.normalized_alias.clone()),
    );
    for alias in read_aliases_full(conn, target_id)? {
        if !expected_target_aliases.contains(&alias.normalized_alias) {
            return Err(KhemnoraError::Conflict(format!(
                "alias `{}` was added to target {target_id} after the merge",
                alias.alias
            )));
        }
    }
    if let Some(alias) = read_aliases_full(conn, source_id)?.into_iter().next() {
        return Err(KhemnoraError::Conflict(format!(
            "alias `{}` was added to merged entity {source_id} after the merge",
            alias.alias
        )));
    }

    let expected_links: BTreeSet<(String, String)> = snapshot
        .target_memory_links
        .iter()
        .chain(snapshot.source_memory_links.iter())
        .map(|row| (row.memory_id.clone(), row.role.clone()))
        .collect();
    for link in read_memory_links(conn, target_id)? {
        if !expected_links.contains(&(link.memory_id.clone(), link.role.clone())) {
            return Err(KhemnoraError::Conflict(format!(
                "memory link {} -> {target_id} ({}) appeared after the merge",
                link.memory_id, link.role
            )));
        }
    }
    if let Some(link) = read_memory_links(conn, source_id)?.into_iter().next() {
        return Err(KhemnoraError::Conflict(format!(
            "memory link {} -> {source_id} appeared after the merge",
            link.memory_id
        )));
    }

    let expected_relationships: BTreeSet<String> = snapshot
        .source_relationships
        .iter()
        .chain(snapshot.target_relationships.iter())
        .map(|row| row.id.clone())
        .collect();
    let current_relationships: Vec<RelationshipSnapshot> = read_relationships_for(conn, source_id)?
        .into_iter()
        .chain(read_relationships_for(conn, target_id)?)
        .collect();
    for relationship in current_relationships {
        if !expected_relationships.contains(&relationship.id) {
            return Err(KhemnoraError::Conflict(format!(
                "relationship {} appeared after the merge",
                relationship.id
            )));
        }
    }

    let expected_claims: BTreeSet<String> = snapshot
        .source_claim_refs
        .iter()
        .chain(snapshot.target_claim_refs.iter())
        .map(|row| row.claim_id.clone())
        .collect();
    for claim in read_claim_refs(conn, target_id)? {
        if !expected_claims.contains(&claim.claim_id) {
            return Err(KhemnoraError::Conflict(format!(
                "claim {} references target {target_id} but was not part of the merge",
                claim.claim_id
            )));
        }
    }

    Ok(())
}

fn restore_entity_row(conn: &Connection, snapshot: &EntityRowSnapshot) -> Result<()> {
    conn.execute(
        "UPDATE entities SET name = ?1, normalized_name = ?2, entity_type = ?3, \
         description = ?4, created_at = ?5, updated_at = ?6, metadata_json = ?7, \
         merged_into = ?8, merged_at = ?9 WHERE id = ?10",
        params![
            snapshot.name,
            snapshot.normalized_name,
            snapshot.entity_type,
            snapshot.description,
            snapshot.created_at,
            snapshot.updated_at,
            snapshot.metadata_json,
            snapshot.merged_into,
            snapshot.merged_at,
            snapshot.id,
        ],
    )?;
    Ok(())
}

fn insert_alias_row(conn: &Connection, row: &AliasSnapshot) -> Result<()> {
    conn.execute(
        "INSERT INTO entity_aliases (entity_id, alias, normalized_alias, alias_kind, language, \
         confidence, source_memory_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            row.entity_id,
            row.alias,
            row.normalized_alias,
            row.alias_kind,
            row.language,
            row.confidence,
            row.source_memory_id,
            row.created_at,
        ],
    )?;
    Ok(())
}

fn insert_relationship_row(conn: &Connection, row: &RelationshipSnapshot) -> Result<()> {
    conn.execute(
        "INSERT INTO relationships (id, from_entity_id, to_entity_id, relation_type, \
         confidence, valid_from, valid_to, source_memory_id, created_at, updated_at, \
         metadata_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            row.id,
            row.from_entity_id,
            row.to_entity_id,
            row.relation_type,
            row.confidence,
            row.valid_from,
            row.valid_to,
            row.source_memory_id,
            row.created_at,
            row.updated_at,
            row.metadata_json,
        ],
    )?;
    Ok(())
}

fn restore_snapshot(
    conn: &Connection,
    snapshot: &MergeSnapshot,
    now: &str,
) -> Result<RestoredCounts> {
    restore_entity_row(conn, &snapshot.source)?;
    restore_entity_row(conn, &snapshot.target)?;

    let source_id = snapshot.source.id.as_str();
    let target_id = snapshot.target.id.as_str();

    conn.execute(
        "DELETE FROM entity_aliases WHERE entity_id = ?1 OR entity_id = ?2",
        params![source_id, target_id],
    )?;
    for row in snapshot
        .source_aliases
        .iter()
        .chain(snapshot.target_aliases.iter())
    {
        insert_alias_row(conn, row)?;
    }

    conn.execute(
        "DELETE FROM memory_entities WHERE entity_id = ?1 OR entity_id = ?2",
        params![source_id, target_id],
    )?;
    for row in snapshot
        .source_memory_links
        .iter()
        .chain(snapshot.target_memory_links.iter())
    {
        conn.execute(
            "INSERT INTO memory_entities (memory_id, entity_id, role, confidence, \
             provenance_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                row.memory_id,
                row.entity_id,
                row.role,
                row.confidence,
                row.provenance_json
            ],
        )?;
    }

    let mut relationships: BTreeMap<String, &RelationshipSnapshot> = BTreeMap::new();
    for row in snapshot
        .source_relationships
        .iter()
        .chain(snapshot.target_relationships.iter())
    {
        relationships.insert(row.id.clone(), row);
    }
    for id in relationships.keys() {
        conn.execute("DELETE FROM relationships WHERE id = ?1", [id])?;
    }
    for row in relationships.values() {
        insert_relationship_row(conn, row)?;
    }

    let mut claim_patches: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
    for row in &snapshot.source_claim_refs {
        let patch = claim_patches.entry(row.claim_id.clone()).or_default();
        if row.subject_entity_id.as_deref() == Some(source_id) {
            patch.0 = Some(source_id.to_string());
        }
        if row.object_entity_id.as_deref() == Some(source_id) {
            patch.1 = Some(source_id.to_string());
        }
    }
    for row in &snapshot.target_claim_refs {
        let patch = claim_patches.entry(row.claim_id.clone()).or_default();
        if row.subject_entity_id.as_deref() == Some(target_id) {
            patch.0 = Some(target_id.to_string());
        }
        if row.object_entity_id.as_deref() == Some(target_id) {
            patch.1 = Some(target_id.to_string());
        }
    }
    let mut claims = 0usize;
    for (claim_id, (subject, object)) in claim_patches {
        let changed = conn.execute(
            "UPDATE claims SET subject_entity_id = COALESCE(?1, subject_entity_id), \
             object_entity_id = COALESCE(?2, object_entity_id), updated_at = ?3 WHERE id = ?4",
            params![subject, object, now, claim_id],
        )?;
        if changed > 0 {
            claims += 1;
        }
    }

    Ok(RestoredCounts {
        aliases: snapshot.source_aliases.len(),
        memory_links: snapshot.source_memory_links.len(),
        relationships: snapshot.source_relationships.len(),
        claims,
    })
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::NewEntity;

    fn setup() -> Store {
        let mut store = Store::open_in_memory().expect("open store");
        store.migrate().expect("migrate");
        store
    }

    fn test_entity(store: &mut Store, name: &str) -> String {
        store
            .create_entity(&NewEntity::new(name, "concept"), "test")
            .expect("create entity")
            .id
    }

    #[test]
    fn alias_kinds_and_roles_normalize_to_stable_labels() {
        assert_eq!(normalize_alias_kind(" Legal  Name "), "legal_name");
        assert_eq!(normalize_alias_kind(""), "alias");
        assert_eq!(normalize_role(" Subject "), "subject");
        assert_eq!(normalize_role(""), "mentioned");
    }

    #[test]
    fn redirect_target_guards_cycles() {
        let mut store = setup();
        let a = test_entity(&mut store, "A");
        let b = test_entity(&mut store, "B");
        store
            .conn
            .execute(
                "UPDATE entities SET merged_into = ?1 WHERE id = ?2",
                params![b, a],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE entities SET merged_into = ?1 WHERE id = ?2",
                params![a, b],
            )
            .unwrap();
        assert!(store.entity_redirect_target(&a).is_err());
    }

    #[test]
    fn validation_reports_invalid_validity_window() {
        let mut store = setup();
        let a = test_entity(&mut store, "A");
        let b = test_entity(&mut store, "B");
        store
            .conn
            .execute(
                "INSERT INTO relationships (id, from_entity_id, to_entity_id, relation_type, \
                 confidence, valid_from, valid_to, created_at, updated_at) \
                 VALUES ('bad-window', ?1, ?2, 'next', 0.5, '2024-06-01', '2024-01-01', \
                 '2024-01-01T00:00:00Z', '2024-01-01T00:00:00Z')",
                params![a, b],
            )
            .unwrap();
        let issues = store.validate_entity_relationships().unwrap();
        assert!(issues
            .iter()
            .any(|issue| issue.kind == "invalid_validity" && issue.detail.contains("bad-window")));
    }
}

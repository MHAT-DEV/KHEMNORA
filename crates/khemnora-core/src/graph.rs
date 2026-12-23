//! Entities, typed relationships, graph traversal and graph validation.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::db::{audit, read_memory, validate_validity, Store};
use crate::error::{KhemnoraError, Result};
use crate::models::{
    validate_unit, Entity, GraphIssue, GraphNeighborhood, Memory, NewEntity, NewRelationship,
    Relationship,
};
use crate::now_rfc3339;

const ENTITY_COLUMNS: &str =
    "id, name, entity_type, description, created_at, updated_at, metadata_json";

const RELATIONSHIP_COLUMNS: &str = "id, from_entity_id, to_entity_id, relation_type, confidence, \
     valid_from, valid_to, source_memory_id, created_at, updated_at, metadata_json";

/// Maximum entities returned by one graph traversal.
const MAX_TRAVERSAL_NODES: usize = 1000;

/// Maximum bipartite nodes visited by one memory-to-memory connection search.
pub const MAX_CONNECTION_NODES: usize = 500;
/// Maximum path length for one memory-to-memory connection search.
pub const MAX_CONNECTION_DEPTH: usize = 6;

/// The stored edge used to reach one connection step.
///
/// Every field is evidence from a real row: nothing is inferred from text
/// similarity. `confidence` is copied from the relationship row and is not a
/// calibrated probability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionVia {
    /// `memory_entity`, `entity_relationship` or `memory_link`.
    pub edge: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_type: Option<String>,
    /// Memory that recorded the relationship, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_memory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// `forward` or `reverse` for a directed entity relationship.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    /// One-line explanation a user can read.
    pub detail: String,
}

/// One outgoing traversal edge from a connection node.
struct ConnectionEdge {
    next: String,
    via: ConnectionVia,
}

/// One node on an explained path between two memories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectionStep {
    /// `memory` or `entity`.
    pub node: String,
    pub id: String,
    /// Short content excerpt or entity name.
    pub label: String,
    /// Edge that reached this step. Absent on the first step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<ConnectionVia>,
}

/// Bounded, explainable connection between two memories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryConnection {
    pub found: bool,
    pub from_memory_id: String,
    pub to_memory_id: String,
    /// Alternating memory and entity steps, shortest path found.
    pub path: Vec<ConnectionStep>,
    /// Entities both memories mention directly.
    pub shared_entities: Vec<String>,
    pub visited_nodes: usize,
    /// True when a depth or node cap stopped the search before it finished.
    pub bounded: bool,
    /// Effective search limits, echoed for explainability.
    #[serde(default)]
    pub depth_limit: usize,
    #[serde(default)]
    pub node_limit: usize,
    /// Malformed or stale graph rows that were skipped or flagged.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One entity with the number of active memories it connects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityCluster {
    pub entity: Entity,
    pub memory_count: usize,
}

/// Normalize a name for matching: trimmed, whitespace collapsed, lowercase.
pub fn normalize_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Normalize an entity type: lowercase with underscores.
pub fn normalize_entity_type(entity_type: &str) -> String {
    let normalized = entity_type.trim().to_lowercase().replace([' ', '-'], "_");
    if normalized.is_empty() {
        "concept".to_string()
    } else {
        normalized
    }
}

/// Normalize a relation type: lowercase with underscores.
pub fn normalize_relation_type(relation_type: &str) -> String {
    relation_type.trim().to_lowercase().replace([' ', '-'], "_")
}

impl Store {
    // ---------------------------------------------------------------- entities

    /// Create an entity with aliases. Names are unique per entity type.
    pub fn create_entity(&mut self, new: &NewEntity, actor: &str) -> Result<Entity> {
        let name = new.name.trim();
        if name.is_empty() {
            return Err(KhemnoraError::Invalid(
                "entity name cannot be empty".to_string(),
            ));
        }
        let entity_type = normalize_entity_type(&new.entity_type);
        let normalized_name = normalize_name(name);
        if let Some(existing) = find_entity_exact(&self.conn, &normalized_name, &entity_type)? {
            return Err(KhemnoraError::Conflict(format!(
                "entity `{name}` of type `{entity_type}` already exists as {existing}"
            )));
        }

        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let metadata = serde_json::to_string(&new.metadata)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO entities (id, name, normalized_name, entity_type, description, \
             created_at, updated_at, metadata_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
            params![
                id,
                name,
                normalized_name,
                entity_type,
                new.description,
                now,
                metadata
            ],
        )?;
        for alias in &new.aliases {
            let alias = alias.trim();
            if alias.is_empty() {
                continue;
            }
            let normalized_alias = normalize_name(alias);
            if normalized_alias == normalized_name {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO entity_aliases (entity_id, alias, normalized_alias) \
                 VALUES (?1, ?2, ?3)",
                params![id, alias, normalized_alias],
            )?;
        }
        let entity = read_entity(&tx, &id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("entity {id} after insert")))?;
        audit(
            &tx,
            actor,
            "entity.create",
            "entity",
            Some(&id),
            serde_json::json!({ "name": entity.name, "type": entity.entity_type }),
        )?;
        tx.commit()?;
        Ok(entity)
    }

    pub fn get_entity(&self, id: &str) -> Result<Option<Entity>> {
        read_entity(&self.conn, id)
    }

    pub fn list_entities(
        &self,
        entity_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Entity>> {
        let entity_type = entity_type.map(normalize_entity_type);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ENTITY_COLUMNS} FROM entities \
             WHERE merged_into IS NULL \
               AND (:type IS NULL OR entity_type = :type) \
             ORDER BY updated_at DESC, id LIMIT :limit OFFSET :offset"
        ))?;
        let rows = stmt.query_map(
            rusqlite::named_params! {
                ":type": entity_type,
                ":limit": limit as i64,
                ":offset": offset as i64,
            },
            entity_from_row,
        )?;
        let mut entities = Vec::new();
        for row in rows {
            let mut entity = row?;
            entity.aliases = read_aliases(&self.conn, &entity.id)?;
            entities.push(entity);
        }
        Ok(entities)
    }

    /// Find an entity by primary name or alias, creating it when absent.
    ///
    /// Exact name matches win over alias matches. Ambiguous matches are an error.
    pub fn resolve_entity(
        &mut self,
        name: &str,
        entity_type: Option<&str>,
        actor: &str,
    ) -> Result<Entity> {
        if name.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "entity name cannot be empty".to_string(),
            ));
        }
        let normalized = normalize_name(name);
        let entity_type = entity_type.map(normalize_entity_type);

        let by_name = find_entity_ids_by_name(&self.conn, &normalized, entity_type.as_deref())?;
        if let Some(entity) = self.unique_match(by_name, name, "name")? {
            return Ok(entity);
        }

        let by_alias = find_entity_ids_by_alias(&self.conn, &normalized, entity_type.as_deref())?;
        if let Some(entity) = self.unique_match(by_alias, name, "alias")? {
            return Ok(entity);
        }

        let new = NewEntity::new(name.trim(), entity_type.as_deref().unwrap_or("concept"));
        self.create_entity(&new, actor)
    }

    fn unique_match(&self, ids: Vec<String>, name: &str, field: &str) -> Result<Option<Entity>> {
        match ids.len() {
            0 => Ok(None),
            1 => self
                .get_entity(&ids[0])?
                .ok_or_else(|| KhemnoraError::NotFound(format!("entity {}", ids[0])))
                .map(Some),
            _ => Err(KhemnoraError::Conflict(format!(
                "{field} `{name}` is ambiguous between entities: {}",
                ids.join(", ")
            ))),
        }
    }

    /// Delete an entity and everything that references it (relationships, links).
    pub fn delete_entity(&mut self, id: &str, actor: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let exists = read_entity(&tx, id)?.is_some();
        if !exists {
            tx.commit()?;
            return Ok(false);
        }
        tx.execute("DELETE FROM entities WHERE id = ?1", [id])?;
        audit(
            &tx,
            actor,
            "entity.delete",
            "entity",
            Some(id),
            serde_json::json!({}),
        )?;
        tx.commit()?;
        Ok(true)
    }

    // ----------------------------------------------------------- relationships

    /// Create a typed relationship between two distinct entities.
    pub fn create_relationship(
        &mut self,
        new: &NewRelationship,
        actor: &str,
    ) -> Result<Relationship> {
        if new.from_entity_id == new.to_entity_id {
            return Err(KhemnoraError::Invalid(
                "a relationship cannot connect an entity to itself".to_string(),
            ));
        }
        if self.get_entity(&new.from_entity_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!(
                "entity {}",
                new.from_entity_id
            )));
        }
        if self.get_entity(&new.to_entity_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!(
                "entity {}",
                new.to_entity_id
            )));
        }
        if let Some(memory_id) = &new.source_memory_id {
            if self.get_memory(memory_id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
            }
        }
        validate_unit("confidence", new.confidence)?;
        validate_validity(&new.valid_from, &new.valid_to)?;

        let relation_type = normalize_relation_type(&new.relation_type);
        if relation_type.is_empty() {
            return Err(KhemnoraError::Invalid(
                "relation type cannot be empty".to_string(),
            ));
        }
        if let Some(existing) = find_relationship(
            &self.conn,
            &new.from_entity_id,
            &new.to_entity_id,
            &relation_type,
        )? {
            return Err(KhemnoraError::Conflict(format!(
                "relationship `{relation_type}` already exists as {existing}"
            )));
        }

        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let metadata = serde_json::to_string(&new.metadata)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO relationships (id, from_entity_id, to_entity_id, relation_type, \
             confidence, valid_from, valid_to, source_memory_id, created_at, updated_at, \
             metadata_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)",
            params![
                id,
                new.from_entity_id,
                new.to_entity_id,
                relation_type,
                new.confidence,
                new.valid_from,
                new.valid_to,
                new.source_memory_id,
                now,
                metadata
            ],
        )?;
        audit(
            &tx,
            actor,
            "relationship.create",
            "relationship",
            Some(&id),
            serde_json::json!({
                "from": new.from_entity_id,
                "to": new.to_entity_id,
                "type": relation_type,
            }),
        )?;
        tx.commit()?;
        read_relationship(&self.conn, &id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("relationship {id} after insert")))
    }

    pub fn get_relationship(&self, id: &str) -> Result<Option<Relationship>> {
        read_relationship(&self.conn, id)
    }

    /// All relationships where `entity_id` is either endpoint, newest first.
    ///
    /// A merged entity resolves to its final target first.
    pub fn relationships_for(&self, entity_id: &str) -> Result<Vec<Relationship>> {
        let entity_id = self
            .entity_redirect_target(entity_id)?
            .unwrap_or_else(|| entity_id.to_string());
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RELATIONSHIP_COLUMNS} FROM relationships \
             WHERE from_entity_id = ?1 OR to_entity_id = ?1 \
             ORDER BY updated_at DESC, id"
        ))?;
        let rows = stmt.query_map([entity_id], relationship_from_row)?;
        let mut relationships = Vec::new();
        for row in rows {
            relationships.push(row?);
        }
        Ok(relationships)
    }

    pub fn delete_relationship(&mut self, id: &str, actor: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let deleted = tx.execute("DELETE FROM relationships WHERE id = ?1", [id])? > 0;
        if deleted {
            audit(
                &tx,
                actor,
                "relationship.delete",
                "relationship",
                Some(id),
                serde_json::json!({}),
            )?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    // ------------------------------------------------------- memory <-> entity

    /// Attach a memory to an entity with a role (default `mentioned`).
    pub fn link_memory_entity(
        &mut self,
        memory_id: &str,
        entity_id: &str,
        role: &str,
        actor: &str,
    ) -> Result<bool> {
        if self.get_memory(memory_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
        }
        if self.get_entity(entity_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("entity {entity_id}")));
        }
        let role = normalize_role(role);
        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO memory_entities (memory_id, entity_id, role) \
             VALUES (?1, ?2, ?3)",
            params![memory_id, entity_id, role],
        )? > 0;
        if inserted {
            audit(
                &self.conn,
                actor,
                "memory.entity.link",
                "memory",
                Some(memory_id),
                serde_json::json!({ "entity_id": entity_id, "role": role }),
            )?;
        }
        Ok(inserted)
    }

    pub fn unlink_memory_entity(
        &mut self,
        memory_id: &str,
        entity_id: &str,
        role: &str,
        actor: &str,
    ) -> Result<bool> {
        let role = normalize_role(role);
        let removed = self.conn.execute(
            "DELETE FROM memory_entities WHERE memory_id = ?1 AND entity_id = ?2 AND role = ?3",
            params![memory_id, entity_id, role],
        )? > 0;
        if removed {
            audit(
                &self.conn,
                actor,
                "memory.entity.unlink",
                "memory",
                Some(memory_id),
                serde_json::json!({ "entity_id": entity_id, "role": role }),
            )?;
        }
        Ok(removed)
    }

    /// Entities mentioned by a memory.
    pub fn memory_entities(&self, memory_id: &str) -> Result<Vec<Entity>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ENTITY_COLUMNS} FROM entities e \
             JOIN memory_entities me ON me.entity_id = e.id \
             WHERE me.memory_id = ?1 ORDER BY me.role, e.name"
        ))?;
        let rows = stmt.query_map([memory_id], entity_from_row)?;
        let mut entities = Vec::new();
        for row in rows {
            let mut entity = row?;
            entity.aliases = read_aliases(&self.conn, &entity.id)?;
            entities.push(entity);
        }
        Ok(entities)
    }

    /// Active memories linked to an entity.
    pub fn entity_memories(&self, entity_id: &str, limit: usize) -> Result<Vec<Memory>> {
        self.entity_memories_page(entity_id, limit, 0)
    }

    /// One deterministic page of active memories linked to an entity.
    ///
    /// The order is total (`updated_at` then id), so offsets do not duplicate
    /// or skip rows while the vault is unchanged.
    pub fn entity_memories_page(
        &self,
        entity_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Memory>> {
        let limit = limit.clamp(1, 500);
        let mut stmt = self.conn.prepare(
            "SELECT me.memory_id FROM memory_entities me \
             JOIN memories m ON m.id = me.memory_id \
             WHERE me.entity_id = ?1 AND m.archived_at IS NULL \
             ORDER BY m.updated_at DESC, m.id LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![entity_id, limit as i64, offset as i64], |row| {
            row.get::<_, String>(0)
        })?;
        let mut memories = Vec::new();
        for row in rows {
            if let Some(memory) = read_memory(&self.conn, &row?)? {
                memories.push(memory);
            }
        }
        Ok(memories)
    }

    // ------------------------------------------------------------------ graph

    /// Breadth-first neighborhood around an entity, up to `depth` hops.
    ///
    /// A merged root resolves to its final target first.
    pub fn graph_neighborhood(&self, root: &str, depth: usize) -> Result<GraphNeighborhood> {
        let root = self
            .entity_redirect_target(root)?
            .unwrap_or_else(|| root.to_string());
        if self.get_entity(&root)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("entity {root}")));
        }
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut edges: BTreeMap<String, Relationship> = BTreeMap::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();

        visited.insert(root.to_string());
        queue.push_back((root.to_string(), 0));

        while let Some((current, distance)) = queue.pop_front() {
            if distance >= depth || visited.len() >= MAX_TRAVERSAL_NODES {
                continue;
            }
            for relationship in self.relationships_for(&current)? {
                let other = if relationship.from_entity_id == current {
                    relationship.to_entity_id.clone()
                } else {
                    relationship.from_entity_id.clone()
                };
                edges.insert(relationship.id.clone(), relationship);
                if !visited.contains(&other) && visited.len() < MAX_TRAVERSAL_NODES {
                    visited.insert(other.clone());
                    queue.push_back((other, distance + 1));
                }
            }
        }

        let mut entities = Vec::new();
        for id in &visited {
            if let Some(entity) = self.get_entity(id)? {
                entities.push(entity);
            }
        }
        let relationships = edges
            .into_values()
            .filter(|r| visited.contains(&r.from_entity_id) && visited.contains(&r.to_entity_id))
            .collect();

        Ok(GraphNeighborhood {
            root: root.to_string(),
            depth,
            entities,
            relationships,
        })
    }

    /// Shortest explainable path between two memories.
    ///
    /// Breadth-first over a bounded bipartite graph of memories, entities,
    /// entity relationships and memory links. Cycles are impossible because
    /// each node is visited once, neighbours are ordered deterministically, and
    /// `bounded` says a cap stopped the search before it could prove that no
    /// path exists. Every step names the stored edge that reached it.
    pub fn memory_connection(
        &self,
        from_memory_id: &str,
        to_memory_id: &str,
        max_depth: Option<usize>,
        max_nodes: Option<usize>,
    ) -> Result<MemoryConnection> {
        for id in [from_memory_id, to_memory_id] {
            if self.get_memory(id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {id}")));
            }
        }
        let depth_limit = max_depth
            .unwrap_or(MAX_CONNECTION_DEPTH)
            .clamp(1, MAX_CONNECTION_DEPTH);
        let node_limit = max_nodes
            .unwrap_or(MAX_CONNECTION_NODES)
            .clamp(2, MAX_CONNECTION_NODES);
        let start = format!("m:{from_memory_id}");
        let goal = format!("m:{to_memory_id}");
        let shared_entities = {
            let from: BTreeSet<String> = self
                .memory_entities(from_memory_id)?
                .into_iter()
                .map(|entity| entity.name)
                .collect();
            self.memory_entities(to_memory_id)?
                .into_iter()
                .map(|entity| entity.name)
                .filter(|name| from.contains(name))
                .collect()
        };
        let notes = self.connection_anomaly_notes()?;

        // node -> (parent node, edge used). A visited node is never enqueued
        // twice, which is both the cycle guard and the duplicate elimination.
        let mut parent: HashMap<String, Option<(String, ConnectionVia)>> = HashMap::new();
        parent.insert(start.clone(), None);
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        queue.push_back((start, 0));
        let mut bounded = false;
        let mut found = from_memory_id == to_memory_id;
        while let Some((key, depth)) = queue.pop_front() {
            if key == goal {
                found = true;
                break;
            }
            if depth >= depth_limit {
                bounded = true;
                continue;
            }
            for edge in self.connection_neighbours(&key, node_limit)? {
                if parent.contains_key(&edge.next) {
                    continue;
                }
                if parent.len() >= node_limit {
                    bounded = true;
                    break;
                }
                parent.insert(edge.next.clone(), Some((key.clone(), edge.via)));
                queue.push_back((edge.next, depth + 1));
            }
        }

        let mut path = Vec::new();
        if found {
            let mut cursor = Some(goal);
            while let Some(key) = cursor {
                let via = parent
                    .get(&key)
                    .and_then(|entry| entry.as_ref())
                    .map(|(_, via)| via.clone());
                if let Some(step) = self.connection_step(&key, via)? {
                    path.push(step);
                }
                cursor = parent
                    .get(&key)
                    .and_then(|entry| entry.as_ref())
                    .map(|(parent_key, _)| parent_key.clone());
            }
            path.reverse();
        }
        Ok(MemoryConnection {
            found,
            from_memory_id: from_memory_id.to_string(),
            to_memory_id: to_memory_id.to_string(),
            path,
            shared_entities,
            visited_nodes: parent.len(),
            bounded,
            depth_limit,
            node_limit,
            notes,
        })
    }

    /// Malformed or stale graph rows that a connection search cannot trust.
    ///
    /// Counted once per search so the result can say what it skipped instead of
    /// silently returning a shorter path.
    fn connection_anomaly_notes(&self) -> Result<Vec<String>> {
        let mut notes = Vec::new();
        let count =
            |sql: &str| -> Result<i64> { Ok(self.conn.query_row(sql, [], |row| row.get(0))?) };
        let orphan_relationships = count(
            "SELECT COUNT(*) FROM relationships r \
             LEFT JOIN entities f ON f.id = r.from_entity_id \
             LEFT JOIN entities t ON t.id = r.to_entity_id \
             WHERE f.id IS NULL OR t.id IS NULL",
        )?;
        if orphan_relationships > 0 {
            notes.push(format!(
                "skipped {orphan_relationships} relationship(s) with a missing endpoint"
            ));
        }
        let orphan_links = count(
            "SELECT COUNT(*) FROM memory_entities me \
             LEFT JOIN memories m ON m.id = me.memory_id \
             LEFT JOIN entities e ON e.id = me.entity_id \
             WHERE m.id IS NULL OR e.id IS NULL",
        )?;
        if orphan_links > 0 {
            notes.push(format!(
                "skipped {orphan_links} memory-entity link(s) with a missing memory or entity"
            ));
        }
        let orphan_memory_links = count(
            "SELECT COUNT(*) FROM memory_links l \
             LEFT JOIN memories f ON f.id = l.from_memory_id \
             LEFT JOIN memories t ON t.id = l.to_memory_id \
             WHERE f.id IS NULL OR t.id IS NULL",
        )?;
        if orphan_memory_links > 0 {
            notes.push(format!(
                "skipped {orphan_memory_links} memory link(s) with a missing memory"
            ));
        }
        let self_relationships =
            count("SELECT COUNT(*) FROM relationships WHERE from_entity_id = to_entity_id")?;
        if self_relationships > 0 {
            notes.push(format!(
                "ignored {self_relationships} relationship(s) from an entity to itself"
            ));
        }
        let invalid_validity = count(
            "SELECT COUNT(*) FROM relationships \
             WHERE valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_from > valid_to",
        )?;
        if invalid_validity > 0 {
            notes.push(format!(
                "{invalid_validity} relationship(s) have valid_from after valid_to; \
                 they are traversed with their inconsistent dates shown"
            ));
        }
        Ok(notes)
    }

    /// Neighbours of one bipartite node (`m:` memory or `e:` entity), with the
    /// stored edge that reaches each one.
    fn connection_neighbours(&self, key: &str, max_nodes: usize) -> Result<Vec<ConnectionEdge>> {
        let (kind, id) = key.split_once(':').unwrap_or(("m", key));
        let limit = max_nodes as i64;
        let mut edges: BTreeMap<String, ConnectionEdge> = BTreeMap::new();
        if kind == "m" {
            let mut stmt = self.conn.prepare(
                "SELECT me.entity_id, me.role FROM memory_entities me \
                 JOIN entities e ON e.id = me.entity_id \
                 WHERE me.memory_id = ?1 ORDER BY me.entity_id, me.role",
            )?;
            let rows = stmt.query_map([id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (entity_id, role) = row?;
                edges
                    .entry(format!("e:{entity_id}"))
                    .or_insert(ConnectionEdge {
                        next: format!("e:{entity_id}"),
                        via: ConnectionVia {
                            edge: "memory_entity".to_string(),
                            relationship_id: None,
                            relation_type: Some(role.clone()),
                            source_memory_id: Some(id.to_string()),
                            confidence: None,
                            direction: None,
                            detail: format!("memory mentions entity with role `{role}`"),
                        },
                    });
            }
            let mut stmt = self.conn.prepare(
                "SELECT l.link_type, l.to_memory_id, l.created_at FROM memory_links l \
                 JOIN memories m ON m.id = l.to_memory_id AND m.archived_at IS NULL \
                 WHERE l.from_memory_id = ?1 \
                 UNION \
                 SELECT l.link_type, l.from_memory_id, l.created_at FROM memory_links l \
                 JOIN memories m ON m.id = l.from_memory_id AND m.archived_at IS NULL \
                 WHERE l.to_memory_id = ?1 \
                 ORDER BY 2, 1",
            )?;
            let rows = stmt.query_map([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (link_type, other, created_at) = row?;
                edges.entry(format!("m:{other}")).or_insert(ConnectionEdge {
                    next: format!("m:{other}"),
                    via: ConnectionVia {
                        edge: "memory_link".to_string(),
                        relationship_id: None,
                        relation_type: Some(link_type.clone()),
                        source_memory_id: Some(id.to_string()),
                        confidence: None,
                        direction: None,
                        detail: format!("memory link `{link_type}` recorded {created_at}"),
                    },
                });
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT DISTINCT me.memory_id FROM memory_entities me \
                 JOIN memories m ON m.id = me.memory_id \
                 WHERE me.entity_id = ?1 AND m.archived_at IS NULL \
                 ORDER BY me.memory_id LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![id, limit], |row| row.get::<_, String>(0))?;
            for row in rows {
                let memory_id = row?;
                edges
                    .entry(format!("m:{memory_id}"))
                    .or_insert(ConnectionEdge {
                        next: format!("m:{memory_id}"),
                        via: ConnectionVia {
                            edge: "memory_entity".to_string(),
                            relationship_id: None,
                            relation_type: Some("mentioned".to_string()),
                            source_memory_id: Some(memory_id.clone()),
                            confidence: None,
                            direction: None,
                            detail: "entity is mentioned by this memory".to_string(),
                        },
                    });
            }
            let mut stmt = self.conn.prepare(
                "SELECT r.id, r.from_entity_id, r.to_entity_id, r.relation_type, \
                        r.confidence, r.source_memory_id, r.valid_from, r.valid_to \
                 FROM relationships r \
                 JOIN entities f ON f.id = r.from_entity_id \
                 JOIN entities t ON t.id = r.to_entity_id \
                 WHERE r.from_entity_id = ?1 OR r.to_entity_id = ?1 \
                 ORDER BY r.to_entity_id, r.from_entity_id, r.relation_type, r.id \
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![id, limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, f64>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })?;
            let now = now_rfc3339();
            for row in rows {
                let (
                    id_,
                    from,
                    to,
                    relation_type,
                    confidence,
                    source_memory_id,
                    valid_from,
                    valid_to,
                ) = row?;
                let (other, direction) = if from == id {
                    (to, "forward")
                } else {
                    (from, "reverse")
                };
                let mut detail = format!(
                    "entity relationship `{relation_type}` ({direction}) confidence {confidence:.2}"
                );
                if let Some(source) = &source_memory_id {
                    detail.push_str(&format!(", recorded by memory {source}"));
                }
                if let Some(from) = &valid_from {
                    detail.push_str(&format!(", valid from {from}"));
                }
                if let Some(to) = &valid_to {
                    if to.as_str() < now.as_str() {
                        detail.push_str(&format!(", expired at {to}"));
                    } else {
                        detail.push_str(&format!(", valid to {to}"));
                    }
                }
                edges.entry(format!("e:{other}")).or_insert(ConnectionEdge {
                    next: format!("e:{other}"),
                    via: ConnectionVia {
                        edge: "entity_relationship".to_string(),
                        relationship_id: Some(id_),
                        relation_type: Some(relation_type),
                        source_memory_id,
                        confidence: Some(confidence),
                        direction: Some(direction.to_string()),
                        detail,
                    },
                });
            }
        }
        Ok(edges.into_values().collect())
    }

    /// Human-readable label for one path node plus the edge that reached it.
    fn connection_step(
        &self,
        key: &str,
        via: Option<ConnectionVia>,
    ) -> Result<Option<ConnectionStep>> {
        let (kind, id) = key.split_once(':').unwrap_or(("m", key));
        if kind == "m" {
            let Some(memory) = self.get_memory(id)? else {
                return Ok(None);
            };
            Ok(Some(ConnectionStep {
                node: "memory".to_string(),
                id: id.to_string(),
                label: crate::ai::truncate_chars(memory.content.trim(), 90),
                via,
            }))
        } else {
            let Some(entity) = self.get_entity(id)? else {
                return Ok(None);
            };
            Ok(Some(ConnectionStep {
                node: "entity".to_string(),
                id: id.to_string(),
                label: entity.name,
                via,
            }))
        }
    }

    /// Active memories with no entity link and no memory link.
    ///
    /// These are the records a graph exploration cannot reach; the list helps
    /// a user connect or archive them deliberately.
    pub fn isolated_memories(&self, limit: usize) -> Result<Vec<Memory>> {
        self.isolated_memories_page(limit, 0)
    }

    /// One deterministic page of the isolated-memory list.
    pub fn isolated_memories_page(&self, limit: usize, offset: usize) -> Result<Vec<Memory>> {
        let limit = limit.clamp(1, 500);
        let mut stmt = self.conn.prepare(
            "SELECT id FROM memories m WHERE m.archived_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM memory_entities me WHERE me.memory_id = m.id) \
             AND NOT EXISTS (SELECT 1 FROM memory_links l \
                 WHERE l.from_memory_id = m.id OR l.to_memory_id = m.id) \
             ORDER BY m.updated_at DESC, m.id LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(params![limit as i64, offset as i64], |row| {
            row.get::<_, String>(0)
        })?;
        let mut memories = Vec::new();
        for row in rows {
            if let Some(memory) = read_memory(&self.conn, &row?)? {
                memories.push(memory);
            }
        }
        Ok(memories)
    }

    /// Entities ordered by how many active memories they connect.
    pub fn entity_clusters(&self, limit: usize) -> Result<Vec<EntityCluster>> {
        let limit = limit.clamp(1, 500);
        let mut stmt = self.conn.prepare(
            "SELECT e.id, e.name, e.entity_type, e.description, e.created_at, e.updated_at, \
                    e.metadata_json, COUNT(DISTINCT me.memory_id) FROM entities e \
             JOIN memory_entities me ON me.entity_id = e.id \
             JOIN memories m ON m.id = me.memory_id AND m.archived_at IS NULL \
             GROUP BY e.id ORDER BY COUNT(DISTINCT me.memory_id) DESC, e.name LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            let entity = entity_from_row(row)?;
            let count: i64 = row.get(7)?;
            Ok(EntityCluster {
                entity,
                memory_count: count.max(0) as usize,
            })
        })?;
        let mut clusters = Vec::new();
        for row in rows {
            clusters.push(row?);
        }
        Ok(clusters)
    }

    /// Check referential and semantic consistency of the graph.
    pub fn validate_graph(&self) -> Result<Vec<GraphIssue>> {
        let mut issues = Vec::new();

        let mut stmt = self.conn.prepare(
            "SELECT r.id FROM relationships r \
             LEFT JOIN entities f ON f.id = r.from_entity_id \
             LEFT JOIN entities t ON t.id = r.to_entity_id \
             WHERE f.id IS NULL OR t.id IS NULL",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            issues.push(GraphIssue {
                kind: "orphan_relationship".into(),
                detail: format!("relationship {} references a missing entity", row?),
            });
        }

        let mut stmt = self
            .conn
            .prepare("SELECT id FROM relationships WHERE from_entity_id = to_entity_id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            issues.push(GraphIssue {
                kind: "self_relationship".into(),
                detail: format!("relationship {} connects an entity to itself", row?),
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT id, valid_from, valid_to FROM relationships \
             WHERE valid_from IS NOT NULL AND valid_to IS NOT NULL AND valid_from > valid_to",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, from, to) = row?;
            issues.push(GraphIssue {
                kind: "invalid_validity".into(),
                detail: format!("relationship {id} has valid_from {from} after valid_to {to}"),
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT normalized_alias, COUNT(DISTINCT entity_id) FROM entity_aliases \
             GROUP BY normalized_alias HAVING COUNT(DISTINCT entity_id) > 1",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (alias, count) = row?;
            issues.push(GraphIssue {
                kind: "ambiguous_alias".into(),
                detail: format!("alias `{alias}` is shared by {count} entities"),
            });
        }

        // An alias that equals another entity's primary name is ambiguous too.
        let mut stmt = self.conn.prepare(
            "SELECT a.normalized_alias, a.entity_id, e2.id FROM entity_aliases a \
             JOIN entities e2 ON e2.normalized_name = a.normalized_alias \
                 AND e2.id <> a.entity_id \
             ORDER BY a.normalized_alias, e2.id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (alias, entity_id, other_id) = row?;
            issues.push(GraphIssue {
                kind: "ambiguous_alias".into(),
                detail: format!(
                    "alias `{alias}` of entity {entity_id} is also the name of entity {other_id}"
                ),
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT me.memory_id, me.entity_id FROM memory_entities me \
             LEFT JOIN memories m ON m.id = me.memory_id \
             LEFT JOIN entities e ON e.id = me.entity_id \
             WHERE m.id IS NULL OR e.id IS NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (memory_id, entity_id) = row?;
            issues.push(GraphIssue {
                kind: "dangling_memory_entity".into(),
                detail: format!("memory {memory_id} links to missing entity {entity_id}"),
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT ml.from_memory_id, ml.to_memory_id FROM memory_links ml \
             LEFT JOIN memories f ON f.id = ml.from_memory_id \
             LEFT JOIN memories t ON t.id = ml.to_memory_id \
             WHERE f.id IS NULL OR t.id IS NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (from, to) = row?;
            issues.push(GraphIssue {
                kind: "dangling_memory_link".into(),
                detail: format!("memory link {from} -> {to} references a missing memory"),
            });
        }

        Ok(issues)
    }
}

// ------------------------------------------------------------------- helpers

fn normalize_role(role: &str) -> String {
    let role = role.trim().to_lowercase().replace([' ', '-'], "_");
    if role.is_empty() {
        "mentioned".to_string()
    } else {
        role
    }
}

fn find_entity_exact(
    conn: &Connection,
    normalized_name: &str,
    entity_type: &str,
) -> Result<Option<String>> {
    let id = conn
        .query_row(
            "SELECT id FROM entities WHERE normalized_name = ?1 AND entity_type = ?2",
            params![normalized_name, entity_type],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(id)
}

fn find_entity_ids_by_name(
    conn: &Connection,
    normalized_name: &str,
    entity_type: Option<&str>,
) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM entities \
         WHERE normalized_name = ?1 AND merged_into IS NULL \
           AND (?2 IS NULL OR entity_type = ?2) \
         ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map(params![normalized_name, entity_type], |row| {
        row.get::<_, String>(0)
    })?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row?);
    }
    Ok(ids)
}

fn find_entity_ids_by_alias(
    conn: &Connection,
    normalized_alias: &str,
    entity_type: Option<&str>,
) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT e.id FROM entity_aliases a \
         JOIN entities e ON e.id = a.entity_id \
         WHERE a.normalized_alias = ?1 AND e.merged_into IS NULL \
           AND (?2 IS NULL OR e.entity_type = ?2) \
         ORDER BY e.created_at, e.id",
    )?;
    let rows = stmt.query_map(params![normalized_alias, entity_type], |row| {
        row.get::<_, String>(0)
    })?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row?);
    }
    Ok(ids)
}

fn find_relationship(
    conn: &Connection,
    from: &str,
    to: &str,
    relation_type: &str,
) -> Result<Option<String>> {
    let id = conn
        .query_row(
            "SELECT id FROM relationships \
             WHERE from_entity_id = ?1 AND to_entity_id = ?2 AND relation_type = ?3",
            params![from, to, relation_type],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(id)
}

fn read_entity(conn: &Connection, id: &str) -> Result<Option<Entity>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ENTITY_COLUMNS} FROM entities WHERE id = ?1"
    ))?;
    let entity = stmt.query_row([id], entity_from_row).optional()?;
    match entity {
        Some(mut entity) => {
            entity.aliases = read_aliases(conn, &entity.id)?;
            Ok(Some(entity))
        }
        None => Ok(None),
    }
}

fn read_aliases(conn: &Connection, entity_id: &str) -> Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT alias FROM entity_aliases WHERE entity_id = ?1 ORDER BY alias")?;
    let rows = stmt.query_map([entity_id], |row| row.get::<_, String>(0))?;
    let mut aliases = Vec::new();
    for row in rows {
        aliases.push(row?);
    }
    Ok(aliases)
}

fn read_relationship(conn: &Connection, id: &str) -> Result<Option<Relationship>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {RELATIONSHIP_COLUMNS} FROM relationships WHERE id = ?1"
    ))?;
    let relationship = stmt.query_row([id], relationship_from_row).optional()?;
    Ok(relationship)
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
        metadata: serde_json::from_str::<Value>(&metadata_json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(err))
        })?,
    })
}

fn relationship_from_row(row: &Row<'_>) -> rusqlite::Result<Relationship> {
    let metadata_json: String = row.get(10)?;
    Ok(Relationship {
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
        metadata: serde_json::from_str::<Value>(&metadata_json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                10,
                rusqlite::types::Type::Text,
                Box::new(err),
            )
        })?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{MemoryKind, NewEntity, NewMemory};

    #[test]
    fn malformed_and_expired_rows_are_reported_not_trusted() {
        let mut store = Store::open_in_memory().expect("open");
        store.migrate().expect("migrate");
        let first_entity = store
            .create_entity(&NewEntity::new("First", "concept"), "test")
            .expect("entity")
            .id;
        let second_entity = store
            .create_entity(&NewEntity::new("Second", "concept"), "test")
            .expect("entity")
            .id;
        let first = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "First record."),
                "test",
            )
            .expect("memory")
            .id;
        let second = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Second record."),
                "test",
            )
            .expect("memory")
            .id;
        store
            .link_memory_entity(&first, &first_entity, "mentioned", "test")
            .expect("link");
        store
            .link_memory_entity(&second, &second_entity, "mentioned", "test")
            .expect("link");
        let mut expired = NewRelationship::new(&first_entity, "was_related", &second_entity);
        expired.valid_from = Some("2020-01-01T00:00:00Z".to_string());
        expired.valid_to = Some("2021-01-01T00:00:00Z".to_string());
        store
            .create_relationship(&expired, "test")
            .expect("relationship");

        // Real databases can hold rows that constraints would reject, for
        // example after a manual repair or an interrupted copy.
        store
            .conn
            .execute_batch("PRAGMA foreign_keys = OFF;")
            .expect("pragma");
        store
            .conn
            .execute(
                "INSERT INTO relationships \
                     (id, from_entity_id, to_entity_id, relation_type, confidence, \
                      valid_from, valid_to, source_memory_id, created_at, updated_at, metadata_json) \
                 VALUES ('broken-relationship', 'missing-from', 'missing-to', 'broken', 0.5, \
                         NULL, NULL, NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '{}')",
                [],
            )
            .expect("orphan relationship");
        store
            .conn
            .execute(
                "INSERT INTO memory_entities (memory_id, entity_id, role) \
                 VALUES ('missing-memory', ?1, 'mentioned')",
                params![first_entity],
            )
            .expect("orphan memory entity");
        store
            .conn
            .execute_batch("PRAGMA foreign_keys = ON;")
            .expect("pragma");

        let connection = store
            .memory_connection(&first, &second, None, None)
            .expect("connection");
        assert!(connection.found);
        let hop = connection
            .path
            .iter()
            .find(|step| step.id == second_entity)
            .expect("second entity");
        assert!(hop.via.as_ref().unwrap().detail.contains("expired"));
        assert!(connection
            .notes
            .iter()
            .any(|note| note.contains("missing endpoint")));
        assert!(connection
            .notes
            .iter()
            .any(|note| note.contains("memory-entity link")));
    }
}

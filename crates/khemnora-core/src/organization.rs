//! Human knowledge organization: spaces, hierarchical collections,
//! many-to-many memberships, tag maintenance and saved views.
//!
//! Organization is metadata *about* knowledge, not a copy of it. Nothing in
//! this module creates, edits or deletes a memory or a document, and spaces are
//! not security boundaries: vault unlock and MCP capabilities remain the
//! authorization model.
//!
//! Invariants:
//! - A knowledge item keeps its existing id in every collection.
//! - An item has at most one primary collection (partial unique index).
//! - Removing a membership or deleting a collection/space never removes the
//!   item it pointed at.
//! - Every write goes through an immediate transaction, is audited, and only
//!   then becomes visible.

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::db::{audit, Store};
use crate::error::{KhemnoraError, Result};
use crate::models::normalize_tags;
use crate::now_rfc3339;

/// Space created for every vault by migration 8.
pub const DEFAULT_SPACE_ID: &str = "space-default";

/// Knowledge identities that can be organized.
pub const ITEM_KINDS: &[&str] = &["memory", "document"];

/// Saved-view scopes owned by the frontend.
pub const VIEW_SCOPES: &[&str] = &["knowledge", "graph", "activity"];

const MAX_NAME: usize = 200;

// ------------------------------------------------------------------- models

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub position: i64,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub space_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub position: i64,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub item_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionMember {
    pub collection_id: String,
    pub item_kind: String,
    pub item_id: String,
    pub is_primary: bool,
    pub added_at: String,
}

/// A membership with the names a human needs to understand it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MembershipView {
    pub collection_id: String,
    pub collection_name: String,
    pub space_id: String,
    pub space_name: String,
    pub item_kind: String,
    pub item_id: String,
    pub is_primary: bool,
    pub added_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionItem {
    pub item_kind: String,
    pub item_id: String,
    pub title: String,
    pub updated_at: String,
    pub archived: bool,
    pub is_primary: bool,
    pub added_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionItems {
    pub items: Vec<CollectionItem>,
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionDeletion {
    pub collection_id: String,
    pub collections_removed: i64,
    pub memberships_removed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceDeletion {
    pub space_id: String,
    pub collections_removed: i64,
    pub memberships_removed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagUsage {
    pub name: String,
    pub memories: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedView {
    pub id: String,
    pub name: String,
    pub scope: String,
    pub config: Value,
    pub created_at: String,
    pub updated_at: String,
}

// -------------------------------------------------------------- patch args

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacePatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub archived: Option<bool>,
}

/// `to_root` distinguishes "move to the space root" from "keep the parent".
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionMove {
    #[serde(default)]
    pub space_id: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub to_root: bool,
    #[serde(default)]
    pub position: Option<i64>,
}

// ------------------------------------------------------------------ helpers

fn clean_name(raw: &str, field: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(KhemnoraError::Invalid(format!("{field} cannot be empty")));
    }
    if name.chars().count() > MAX_NAME {
        return Err(KhemnoraError::Invalid(format!(
            "{field} is longer than {MAX_NAME} characters"
        )));
    }
    Ok(name.to_string())
}

fn clean_description(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn clean_item_kind(raw: &str) -> Result<String> {
    let kind = raw.trim().to_lowercase();
    if ITEM_KINDS.contains(&kind.as_str()) {
        Ok(kind)
    } else {
        Err(KhemnoraError::Invalid(format!(
            "unknown knowledge kind `{raw}` (expected memory or document)"
        )))
    }
}

fn item_exists(conn: &rusqlite::Connection, kind: &str, id: &str) -> Result<bool> {
    let sql = match kind {
        "memory" => "SELECT EXISTS(SELECT 1 FROM memories WHERE id = ?1)",
        "document" => "SELECT EXISTS(SELECT 1 FROM documents WHERE id = ?1)",
        _ => return Ok(false),
    };
    Ok(conn.query_row(sql, [id], |row| row.get(0))?)
}

fn require_item(conn: &rusqlite::Connection, kind: &str, id: &str) -> Result<()> {
    if item_exists(conn, kind, id)? {
        Ok(())
    } else {
        Err(KhemnoraError::NotFound(format!("{kind} {id}")))
    }
}

fn clean_tag(raw: &str) -> Result<String> {
    normalize_tags(&[raw.to_string()])
        .into_iter()
        .next()
        .ok_or_else(|| KhemnoraError::Invalid("tag name cannot be empty".to_string()))
}

fn space_from_row(row: &Row<'_>) -> rusqlite::Result<Space> {
    Ok(Space {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        position: row.get(3)?,
        archived_at: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn collection_from_row(row: &Row<'_>) -> rusqlite::Result<Collection> {
    Ok(Collection {
        id: row.get(0)?,
        space_id: row.get(1)?,
        parent_id: row.get(2)?,
        name: row.get(3)?,
        description: row.get(4)?,
        position: row.get(5)?,
        archived_at: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        item_count: row.get(9)?,
    })
}

const SPACE_COLUMNS: &str = "id, name, description, position, archived_at, created_at, updated_at";

const COLLECTION_COLUMNS: &str = "c.id, c.space_id, c.parent_id, c.name, c.description, \
     c.position, c.archived_at, c.created_at, c.updated_at, \
     (SELECT COUNT(*) FROM collection_members cm WHERE cm.collection_id = c.id)";

fn saved_view_from_row(row: &Row<'_>) -> rusqlite::Result<SavedView> {
    let config_json: String = row.get(3)?;
    let config = serde_json::from_str(&config_json).unwrap_or(Value::Null);
    Ok(SavedView {
        id: row.get(0)?,
        name: row.get(1)?,
        scope: row.get(2)?,
        config,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

// ------------------------------------------------------------------- store

impl Store {
    // ------------------------------------------------------------- spaces

    pub fn list_spaces(&self, include_archived: bool) -> Result<Vec<Space>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SPACE_COLUMNS} FROM spaces \
             WHERE (?1 = 1 OR archived_at IS NULL) ORDER BY position, name"
        ))?;
        let rows = stmt.query_map([include_archived], space_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_space(&self, id: &str) -> Result<Option<Space>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {SPACE_COLUMNS} FROM spaces WHERE id = ?1"),
                [id],
                space_from_row,
            )
            .optional()?)
    }

    pub fn create_space(
        &mut self,
        name: &str,
        description: Option<&str>,
        actor: &str,
    ) -> Result<Space> {
        let name = clean_name(name, "space name")?;
        if self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM spaces WHERE name = ?1)",
            [&name],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(KhemnoraError::Conflict(format!(
                "a space named `{name}` already exists"
            )));
        }
        let id = format!("space-{}", Uuid::new_v4());
        let now = now_rfc3339();
        let position: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM spaces",
            [],
            |row| row.get(0),
        )?;
        let description = clean_description(description);
        {
            let tx = self.transaction()?;
            tx.execute(
                "INSERT INTO spaces (id, name, description, position, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![id, name, description, position, now],
            )?;
            audit(
                &tx,
                actor,
                "space.create",
                "space",
                Some(&id),
                serde_json::json!({ "name": name }),
            )?;
            tx.commit()?;
        }
        self.get_space(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("space {id} after insert")))
    }

    pub fn update_space(&mut self, id: &str, patch: SpacePatch, actor: &str) -> Result<Space> {
        let current = self
            .get_space(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("space {id}")))?;
        let name = match patch.name {
            Some(raw) => {
                let name = clean_name(&raw, "space name")?;
                let taken: bool = self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM spaces WHERE name = ?1 AND id <> ?2)",
                    params![name, id],
                    |row| row.get(0),
                )?;
                if taken {
                    return Err(KhemnoraError::Conflict(format!(
                        "a space named `{name}` already exists"
                    )));
                }
                name
            }
            None => current.name,
        };
        let description = match patch.description {
            Some(raw) => clean_description(Some(&raw)),
            None => current.description,
        };
        let archived_at = match patch.archived {
            Some(true) => current.archived_at.or_else(|| Some(now_rfc3339())),
            Some(false) => None,
            None => current.archived_at,
        };
        {
            let tx = self.transaction()?;
            tx.execute(
                "UPDATE spaces SET name = ?1, description = ?2, archived_at = ?3, updated_at = ?4 \
                 WHERE id = ?5",
                params![name, description, archived_at, now_rfc3339(), id],
            )?;
            audit(
                &tx,
                actor,
                "space.update",
                "space",
                Some(id),
                serde_json::json!({
                    "name": name,
                    "archived": archived_at.is_some(),
                }),
            )?;
            tx.commit()?;
        }
        self.get_space(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("space {id}")))
    }

    /// Delete a space and its collection tree. Knowledge items are untouched
    /// and keep every other membership. The last remaining space is kept so
    /// the UI always has somewhere to place new work.
    pub fn delete_space(&mut self, id: &str, confirm: bool, actor: &str) -> Result<SpaceDeletion> {
        if !confirm {
            return Err(KhemnoraError::Invalid(
                "deleting a space removes its collection tree: pass confirm=true".to_string(),
            ));
        }
        if self.get_space(id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("space {id}")));
        }
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM spaces", [], |row| row.get(0))?;
        if total <= 1 {
            return Err(KhemnoraError::Invalid(
                "the last space cannot be deleted; create another space first".to_string(),
            ));
        }
        let collections: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM collections WHERE space_id = ?1",
            [id],
            |row| row.get(0),
        )?;
        let memberships: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM collection_members \
             WHERE collection_id IN (SELECT id FROM collections WHERE space_id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        {
            let tx = self.transaction()?;
            tx.execute("DELETE FROM spaces WHERE id = ?1", [id])?;
            audit(
                &tx,
                actor,
                "space.delete",
                "space",
                Some(id),
                serde_json::json!({
                    "collections": collections,
                    "memberships": memberships,
                }),
            )?;
            tx.commit()?;
        }
        Ok(SpaceDeletion {
            space_id: id.to_string(),
            collections_removed: collections,
            memberships_removed: memberships,
        })
    }

    // -------------------------------------------------------- collections

    pub fn list_collections(
        &self,
        space_id: Option<&str>,
        include_archived: bool,
    ) -> Result<Vec<Collection>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLLECTION_COLUMNS} FROM collections c \
             WHERE (?1 IS NULL OR c.space_id = ?1) AND (?2 = 1 OR c.archived_at IS NULL) \
             ORDER BY c.space_id, c.position, c.name"
        ))?;
        let rows = stmt.query_map(params![space_id, include_archived], collection_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_collection(&self, id: &str) -> Result<Option<Collection>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLLECTION_COLUMNS} FROM collections c WHERE c.id = ?1"),
                [id],
                collection_from_row,
            )
            .optional()?)
    }

    pub fn create_collection(
        &mut self,
        space_id: &str,
        parent_id: Option<&str>,
        name: &str,
        description: Option<&str>,
        actor: &str,
    ) -> Result<Collection> {
        let name = clean_name(name, "collection name")?;
        if self.get_space(space_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("space {space_id}")));
        }
        if let Some(parent) = parent_id {
            let parent = self
                .get_collection(parent)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("collection {parent}")))?;
            if parent.space_id != space_id {
                return Err(KhemnoraError::Invalid(
                    "a collection can only be nested inside its own space".to_string(),
                ));
            }
        }
        let duplicate: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM collections \
             WHERE space_id = ?1 AND parent_id IS ?2 AND name = ?3)",
            params![space_id, parent_id, name],
            |row| row.get(0),
        )?;
        if duplicate {
            return Err(KhemnoraError::Conflict(format!(
                "a collection named `{name}` already exists here"
            )));
        }
        let id = format!("col-{}", Uuid::new_v4());
        let now = now_rfc3339();
        let position: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM collections \
             WHERE space_id = ?1 AND parent_id IS ?2",
            params![space_id, parent_id],
            |row| row.get(0),
        )?;
        let description = clean_description(description);
        {
            let tx = self.transaction()?;
            tx.execute(
                "INSERT INTO collections \
                 (id, space_id, parent_id, name, description, position, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![id, space_id, parent_id, name, description, position, now],
            )?;
            audit(
                &tx,
                actor,
                "collection.create",
                "collection",
                Some(&id),
                serde_json::json!({ "space": space_id, "parent": parent_id, "name": name }),
            )?;
            tx.commit()?;
        }
        self.get_collection(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("collection {id} after insert")))
    }

    pub fn update_collection(
        &mut self,
        id: &str,
        patch: CollectionPatch,
        actor: &str,
    ) -> Result<Collection> {
        let current = self
            .get_collection(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("collection {id}")))?;
        let name = match patch.name {
            Some(raw) => {
                let name = clean_name(&raw, "collection name")?;
                let taken: bool = self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM collections \
                     WHERE space_id = ?1 AND parent_id IS ?2 AND name = ?3 AND id <> ?4)",
                    params![current.space_id, current.parent_id, name, id],
                    |row| row.get(0),
                )?;
                if taken {
                    return Err(KhemnoraError::Conflict(format!(
                        "a collection named `{name}` already exists here"
                    )));
                }
                name
            }
            None => current.name,
        };
        let description = match patch.description {
            Some(raw) => clean_description(Some(&raw)),
            None => current.description,
        };
        let archived_at = match patch.archived {
            Some(true) => current.archived_at.or_else(|| Some(now_rfc3339())),
            Some(false) => None,
            None => current.archived_at,
        };
        {
            let tx = self.transaction()?;
            tx.execute(
                "UPDATE collections SET name = ?1, description = ?2, archived_at = ?3, \
                 updated_at = ?4 WHERE id = ?5",
                params![name, description, archived_at, now_rfc3339(), id],
            )?;
            audit(
                &tx,
                actor,
                "collection.update",
                "collection",
                Some(id),
                serde_json::json!({ "name": name, "archived": archived_at.is_some() }),
            )?;
            tx.commit()?;
        }
        self.get_collection(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("collection {id}")))
    }

    /// Re-parent or re-space a collection. Cycles are rejected before writing.
    pub fn move_collection(
        &mut self,
        id: &str,
        change: CollectionMove,
        actor: &str,
    ) -> Result<Collection> {
        let current = self
            .get_collection(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("collection {id}")))?;
        let space_id = change.space_id.unwrap_or(current.space_id.clone());
        if self.get_space(&space_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("space {space_id}")));
        }
        let parent_id = if change.to_root {
            None
        } else if let Some(parent) = change.parent_id {
            Some(parent)
        } else {
            current.parent_id.clone()
        };
        if let Some(parent) = &parent_id {
            let parent_row = self
                .get_collection(parent)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("collection {parent}")))?;
            if parent_row.space_id != space_id {
                return Err(KhemnoraError::Invalid(
                    "a collection can only be nested inside its own space".to_string(),
                ));
            }
            // Walk up from the new parent: reaching `id` would create a cycle.
            let mut cursor = Some(parent_row);
            let mut hops = 0;
            while let Some(node) = cursor {
                if node.id == id {
                    return Err(KhemnoraError::Invalid(
                        "a collection cannot be moved inside itself or its descendants".to_string(),
                    ));
                }
                hops += 1;
                if hops > 10_000 {
                    return Err(KhemnoraError::Invalid(
                        "collection hierarchy is too deep or contains a cycle".to_string(),
                    ));
                }
                cursor = match node.parent_id {
                    Some(parent_id) => self.get_collection(&parent_id)?,
                    None => None,
                };
            }
        }
        let position = match change.position {
            Some(value) => value,
            None => self.conn.query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM collections \
                 WHERE space_id = ?1 AND parent_id IS ?2 AND id <> ?3",
                params![space_id, parent_id, id],
                |row| row.get(0),
            )?,
        };
        {
            let tx = self.transaction()?;
            tx.execute(
                "UPDATE collections SET space_id = ?1, parent_id = ?2, position = ?3, \
                 updated_at = ?4 WHERE id = ?5",
                params![space_id, parent_id, position, now_rfc3339(), id],
            )?;
            audit(
                &tx,
                actor,
                "collection.move",
                "collection",
                Some(id),
                serde_json::json!({
                    "space": space_id,
                    "parent": parent_id,
                    "position": position,
                }),
            )?;
            tx.commit()?;
        }
        self.get_collection(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("collection {id}")))
    }

    /// Delete a collection subtree. Its memberships go away; knowledge does not.
    pub fn delete_collection(
        &mut self,
        id: &str,
        confirm: bool,
        actor: &str,
    ) -> Result<CollectionDeletion> {
        if !confirm {
            return Err(KhemnoraError::Invalid(
                "deleting a collection removes its memberships: pass confirm=true".to_string(),
            ));
        }
        if self.get_collection(id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("collection {id}")));
        }
        let collections: i64 = self.conn.query_row(
            "WITH RECURSIVE subtree(id) AS ( \
                 SELECT id FROM collections WHERE id = ?1 \
                 UNION ALL \
                 SELECT c.id FROM collections c JOIN subtree s ON c.parent_id = s.id) \
             SELECT COUNT(*) FROM subtree",
            [id],
            |row| row.get(0),
        )?;
        let memberships: i64 = self.conn.query_row(
            "WITH RECURSIVE subtree(id) AS ( \
                 SELECT id FROM collections WHERE id = ?1 \
                 UNION ALL \
                 SELECT c.id FROM collections c JOIN subtree s ON c.parent_id = s.id) \
             SELECT COUNT(*) FROM collection_members \
             WHERE collection_id IN (SELECT id FROM subtree)",
            [id],
            |row| row.get(0),
        )?;
        {
            let tx = self.transaction()?;
            tx.execute("DELETE FROM collections WHERE id = ?1", [id])?;
            audit(
                &tx,
                actor,
                "collection.delete",
                "collection",
                Some(id),
                serde_json::json!({
                    "collections": collections,
                    "memberships": memberships,
                }),
            )?;
            tx.commit()?;
        }
        Ok(CollectionDeletion {
            collection_id: id.to_string(),
            collections_removed: collections,
            memberships_removed: memberships,
        })
    }

    // -------------------------------------------------------- memberships

    /// Add an item to a collection. With `primary` the item's previous primary
    /// location is demoted in the same transaction. Repeating the call is
    /// idempotent and writes no second audit entry.
    pub fn add_to_collection(
        &mut self,
        collection_id: &str,
        item_kind: &str,
        item_id: &str,
        primary: bool,
        actor: &str,
    ) -> Result<CollectionMember> {
        let kind = clean_item_kind(item_kind)?;
        let collection = self
            .get_collection(collection_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("collection {collection_id}")))?;
        if collection.archived_at.is_some() {
            return Err(KhemnoraError::Invalid(
                "cannot add knowledge to an archived collection".to_string(),
            ));
        }
        require_item(&self.conn, &kind, item_id)?;
        let existing: Option<bool> = self
            .conn
            .query_row(
                "SELECT is_primary FROM collection_members \
                 WHERE collection_id = ?1 AND item_kind = ?2 AND item_id = ?3",
                params![collection_id, kind, item_id],
                |row| row.get(0),
            )
            .optional()?;
        if existing == Some(true) || (existing == Some(false) && !primary) {
            let added_at = self.conn.query_row(
                "SELECT added_at FROM collection_members \
                 WHERE collection_id = ?1 AND item_kind = ?2 AND item_id = ?3",
                params![collection_id, kind, item_id],
                |row| row.get(0),
            )?;
            return Ok(CollectionMember {
                collection_id: collection_id.to_string(),
                item_kind: kind,
                item_id: item_id.to_string(),
                is_primary: existing.unwrap_or(false),
                added_at,
            });
        }
        let now = now_rfc3339();
        {
            let tx = self.transaction()?;
            if primary {
                tx.execute(
                    "UPDATE collection_members SET is_primary = 0 \
                     WHERE item_kind = ?1 AND item_id = ?2",
                    params![kind, item_id],
                )?;
            }
            tx.execute(
                "INSERT INTO collection_members \
                 (collection_id, item_kind, item_id, is_primary, added_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(collection_id, item_kind, item_id) DO UPDATE SET \
                   is_primary = CASE WHEN excluded.is_primary = 1 THEN 1 \
                                     ELSE collection_members.is_primary END",
                params![collection_id, kind, item_id, primary, now],
            )?;
            audit(
                &tx,
                actor,
                "collection.member.add",
                &kind,
                Some(item_id),
                serde_json::json!({ "collection": collection_id, "primary": primary }),
            )?;
            tx.commit()?;
        }
        Ok(CollectionMember {
            collection_id: collection_id.to_string(),
            item_kind: kind,
            item_id: item_id.to_string(),
            is_primary: primary,
            added_at: now,
        })
    }

    pub fn remove_from_collection(
        &mut self,
        collection_id: &str,
        item_kind: &str,
        item_id: &str,
        actor: &str,
    ) -> Result<bool> {
        let kind = clean_item_kind(item_kind)?;
        let tx = self.transaction()?;
        let removed = tx.execute(
            "DELETE FROM collection_members \
             WHERE collection_id = ?1 AND item_kind = ?2 AND item_id = ?3",
            params![collection_id, kind, item_id],
        )? > 0;
        if removed {
            audit(
                &tx,
                actor,
                "collection.member.remove",
                &kind,
                Some(item_id),
                serde_json::json!({ "collection": collection_id }),
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Set or clear the primary location. The collection must already contain
    /// the item; membership is never created implicitly here.
    pub fn set_primary_collection(
        &mut self,
        item_kind: &str,
        item_id: &str,
        collection_id: Option<&str>,
        actor: &str,
    ) -> Result<()> {
        let kind = clean_item_kind(item_kind)?;
        require_item(&self.conn, &kind, item_id)?;
        if let Some(collection) = collection_id {
            let member: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM collection_members \
                 WHERE collection_id = ?1 AND item_kind = ?2 AND item_id = ?3)",
                params![collection, kind, item_id],
                |row| row.get(0),
            )?;
            if !member {
                return Err(KhemnoraError::Invalid(
                    "add the item to the collection before making it primary".to_string(),
                ));
            }
        }
        {
            let tx = self.transaction()?;
            tx.execute(
                "UPDATE collection_members SET is_primary = 0 \
                 WHERE item_kind = ?1 AND item_id = ?2",
                params![kind, item_id],
            )?;
            if let Some(collection) = collection_id {
                tx.execute(
                    "UPDATE collection_members SET is_primary = 1 \
                     WHERE collection_id = ?1 AND item_kind = ?2 AND item_id = ?3",
                    params![collection, kind, item_id],
                )?;
            }
            audit(
                &tx,
                actor,
                "collection.primary.set",
                &kind,
                Some(item_id),
                serde_json::json!({ "collection": collection_id }),
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn item_memberships(&self, item_kind: &str, item_id: &str) -> Result<Vec<MembershipView>> {
        let kind = clean_item_kind(item_kind)?;
        let mut stmt = self.conn.prepare(
            "SELECT cm.collection_id, c.name, c.space_id, s.name, cm.item_kind, cm.item_id, \
                    cm.is_primary, cm.added_at \
             FROM collection_members cm \
             JOIN collections c ON c.id = cm.collection_id \
             JOIN spaces s ON s.id = c.space_id \
             WHERE cm.item_kind = ?1 AND cm.item_id = ?2 \
             ORDER BY cm.is_primary DESC, s.name, c.name",
        )?;
        let rows = stmt.query_map(params![kind, item_id], |row| {
            Ok(MembershipView {
                collection_id: row.get(0)?,
                collection_name: row.get(1)?,
                space_id: row.get(2)?,
                space_name: row.get(3)?,
                item_kind: row.get(4)?,
                item_id: row.get(5)?,
                is_primary: row.get(6)?,
                added_at: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// One page of a collection's contents. Orphan memberships are skipped by
    /// the join so a deleted item never appears twice or as a ghost.
    pub fn collection_items(
        &self,
        collection_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<CollectionItems> {
        // Joins instead of a per-row EXISTS: one index lookup per membership
        // either way, but the planner can stream the two tables in order.
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM collection_members cm \
             LEFT JOIN memories m ON cm.item_kind = 'memory' AND m.id = cm.item_id \
             LEFT JOIN documents d ON cm.item_kind = 'document' AND d.id = cm.item_id \
             WHERE cm.collection_id = ?1 AND (m.id IS NOT NULL OR d.id IS NOT NULL)",
            [collection_id],
            |row| row.get(0),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT cm.item_kind, cm.item_id, cm.is_primary, cm.added_at, \
                    COALESCE(m.content, d.title), COALESCE(m.updated_at, d.updated_at), \
                    COALESCE(m.archived_at IS NOT NULL, 0) \
             FROM collection_members cm \
             LEFT JOIN memories m ON cm.item_kind = 'memory' AND m.id = cm.item_id \
             LEFT JOIN documents d ON cm.item_kind = 'document' AND d.id = cm.item_id \
             WHERE cm.collection_id = ?1 AND (m.id IS NOT NULL OR d.id IS NOT NULL) \
             ORDER BY cm.added_at DESC, cm.item_id \
             LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![collection_id, limit as i64, offset as i64], |row| {
            let content: String = row.get(4)?;
            let title: String = content
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(160)
                .collect();
            Ok(CollectionItem {
                item_kind: row.get(0)?,
                item_id: row.get(1)?,
                title,
                updated_at: row.get(5)?,
                archived: row.get(6)?,
                is_primary: row.get(2)?,
                added_at: row.get(3)?,
            })
        })?;
        Ok(CollectionItems {
            items: rows.collect::<rusqlite::Result<Vec<_>>>()?,
            total,
        })
    }

    // ---------------------------------------------------------------- tags

    pub fn tags_usage(&self) -> Result<Vec<TagUsage>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.name, COUNT(mt.memory_id) FROM tags t \
             LEFT JOIN memory_tags mt ON mt.tag_id = t.id \
             GROUP BY t.id ORDER BY t.name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(TagUsage {
                name: row.get(0)?,
                memories: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn unused_tags(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.name FROM tags t \
             WHERE NOT EXISTS (SELECT 1 FROM memory_tags mt WHERE mt.tag_id = t.id) \
             ORDER BY t.name",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Rename a tag. If the target exists this is a conflict: merging is an
    /// explicit, separate operation because it combines two tag histories.
    pub fn tag_rename(&mut self, from: &str, to: &str, actor: &str) -> Result<TagUsage> {
        let from = clean_tag(from)?;
        let to = clean_tag(to)?;
        if from == to {
            return self.tag_usage(&from);
        }
        if !self.tag_exists(&from)? {
            return Err(KhemnoraError::NotFound(format!("tag {from}")));
        }
        if self.tag_exists(&to)? {
            return Err(KhemnoraError::Conflict(format!(
                "tag `{to}` already exists; merge `{from}` into it instead"
            )));
        }
        {
            let tx = self.transaction()?;
            tx.execute(
                "UPDATE tags SET name = ?1 WHERE name = ?2",
                params![to, from],
            )?;
            audit(
                &tx,
                actor,
                "tag.rename",
                "tag",
                None,
                serde_json::json!({ "from": from, "to": to }),
            )?;
            tx.commit()?;
        }
        self.tag_usage(&to)
    }

    /// Merge `from` into `into`: assignments are re-pointed, then the source
    /// tag row is removed. No memory is edited or deleted.
    pub fn tag_merge(&mut self, from: &str, into: &str, actor: &str) -> Result<TagUsage> {
        let from = clean_tag(from)?;
        let into = clean_tag(into)?;
        if from == into {
            return self.tag_usage(&from);
        }
        if !self.tag_exists(&from)? {
            return Err(KhemnoraError::NotFound(format!("tag {from}")));
        }
        let moved;
        {
            let tx = self.transaction()?;
            tx.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", [&into])?;
            let target_id: i64 =
                tx.query_row("SELECT id FROM tags WHERE name = ?1", [&into], |row| {
                    row.get(0)
                })?;
            let source_id: i64 =
                tx.query_row("SELECT id FROM tags WHERE name = ?1", [&from], |row| {
                    row.get(0)
                })?;
            moved = tx.execute(
                "INSERT OR IGNORE INTO memory_tags (memory_id, tag_id) \
                 SELECT memory_id, ?1 FROM memory_tags WHERE tag_id = ?2",
                params![target_id, source_id],
            )?;
            tx.execute("DELETE FROM tags WHERE id = ?1", [source_id])?;
            audit(
                &tx,
                actor,
                "tag.merge",
                "tag",
                None,
                serde_json::json!({ "from": from, "into": into, "moved": moved }),
            )?;
            tx.commit()?;
        }
        self.tag_usage(&into)
    }

    /// Delete a tag and its assignments. Memories keep their content.
    pub fn tag_delete(&mut self, name: &str, actor: &str) -> Result<bool> {
        let name = clean_tag(name)?;
        let tx = self.transaction()?;
        let id: Option<i64> = tx
            .query_row("SELECT id FROM tags WHERE name = ?1", [&name], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(id) = id else {
            tx.commit()?;
            return Ok(false);
        };
        let removed = tx.execute("DELETE FROM memory_tags WHERE tag_id = ?1", [id])?;
        tx.execute("DELETE FROM tags WHERE id = ?1", [id])?;
        audit(
            &tx,
            actor,
            "tag.delete",
            "tag",
            None,
            serde_json::json!({ "name": name, "assignments_removed": removed }),
        )?;
        tx.commit()?;
        Ok(true)
    }

    fn tag_exists(&self, name: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tags WHERE name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    }

    fn tag_usage(&self, name: &str) -> Result<TagUsage> {
        let memories: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_tags mt JOIN tags t ON t.id = mt.tag_id \
             WHERE t.name = ?1",
            [name],
            |row| row.get(0),
        )?;
        Ok(TagUsage {
            name: name.to_string(),
            memories,
        })
    }

    // ---------------------------------------------------------- saved views

    pub fn list_saved_views(&self, scope: Option<&str>) -> Result<Vec<SavedView>> {
        if let Some(scope) = scope {
            validate_scope(scope)?;
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, name, scope, config_json, created_at, updated_at FROM saved_views \
             WHERE (?1 IS NULL OR scope = ?1) ORDER BY scope, name",
        )?;
        let rows = stmt.query_map([scope], saved_view_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn create_saved_view(
        &mut self,
        name: &str,
        scope: &str,
        config: Value,
        actor: &str,
    ) -> Result<SavedView> {
        let name = clean_name(name, "view name")?;
        validate_scope(scope)?;
        if self.saved_view_name_exists(scope, &name, None)? {
            return Err(KhemnoraError::Conflict(format!(
                "a saved view named `{name}` already exists in this scope"
            )));
        }
        let id = format!("view-{}", Uuid::new_v4());
        let now = now_rfc3339();
        let config_json = serde_json::to_string(&config)?;
        {
            let tx = self.transaction()?;
            tx.execute(
                "INSERT INTO saved_views (id, name, scope, config_json, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![id, name, scope, config_json, now],
            )?;
            audit(
                &tx,
                actor,
                "saved_view.create",
                "saved_view",
                Some(&id),
                serde_json::json!({ "name": name, "scope": scope }),
            )?;
            tx.commit()?;
        }
        self.get_saved_view(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("saved view {id} after insert")))
    }

    pub fn update_saved_view(
        &mut self,
        id: &str,
        name: Option<&str>,
        config: Option<Value>,
        actor: &str,
    ) -> Result<SavedView> {
        let current = self
            .get_saved_view(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("saved view {id}")))?;
        let name = match name {
            Some(raw) => {
                let name = clean_name(raw, "view name")?;
                if self.saved_view_name_exists(&current.scope, &name, Some(id))? {
                    return Err(KhemnoraError::Conflict(format!(
                        "a saved view named `{name}` already exists in this scope"
                    )));
                }
                name
            }
            None => current.name,
        };
        let config = config.unwrap_or(current.config);
        let config_json = serde_json::to_string(&config)?;
        {
            let tx = self.transaction()?;
            tx.execute(
                "UPDATE saved_views SET name = ?1, config_json = ?2, updated_at = ?3 WHERE id = ?4",
                params![name, config_json, now_rfc3339(), id],
            )?;
            audit(
                &tx,
                actor,
                "saved_view.update",
                "saved_view",
                Some(id),
                serde_json::json!({ "name": name }),
            )?;
            tx.commit()?;
        }
        self.get_saved_view(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("saved view {id}")))
    }

    pub fn delete_saved_view(&mut self, id: &str, actor: &str) -> Result<bool> {
        let tx = self.transaction()?;
        let removed = tx.execute("DELETE FROM saved_views WHERE id = ?1", [id])? > 0;
        if removed {
            audit(
                &tx,
                actor,
                "saved_view.delete",
                "saved_view",
                Some(id),
                serde_json::json!({}),
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    fn get_saved_view(&self, id: &str) -> Result<Option<SavedView>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, scope, config_json, created_at, updated_at \
                 FROM saved_views WHERE id = ?1",
                [id],
                saved_view_from_row,
            )
            .optional()?)
    }

    fn saved_view_name_exists(
        &self,
        scope: &str,
        name: &str,
        except: Option<&str>,
    ) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM saved_views \
             WHERE scope = ?1 AND name = ?2 AND (?3 IS NULL OR id <> ?3))",
            params![scope, name, except],
            |row| row.get(0),
        )?)
    }
}

fn validate_scope(scope: &str) -> Result<()> {
    if VIEW_SCOPES.contains(&scope) {
        Ok(())
    } else {
        Err(KhemnoraError::Invalid(format!(
            "unknown saved-view scope `{scope}` (expected knowledge, graph or activity)"
        )))
    }
}

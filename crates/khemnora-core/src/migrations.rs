use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

/// One forward-only schema migration.
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

/// All known migrations, in order. Never edit an applied migration; append a new one.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_schema",
        sql: include_str!("../migrations/0001_initial.sql"),
    },
    Migration {
        version: 2,
        name: "entities_graph",
        sql: include_str!("../migrations/0002_entities_graph.sql"),
    },
    Migration {
        version: 3,
        name: "search_index",
        sql: include_str!("../migrations/0003_search_index.sql"),
    },
    Migration {
        version: 4,
        name: "phase8_indexes",
        sql: include_str!("../migrations/0004_phase8_indexes.sql"),
    },
    Migration {
        version: 5,
        name: "phase9_security_audit",
        sql: include_str!("../migrations/0005_phase9_security_audit.sql"),
    },
    Migration {
        version: 6,
        name: "phase10_ann",
        sql: include_str!("../migrations/0006_phase10_ann.sql"),
    },
    Migration {
        version: 7,
        name: "phase11_knowledge",
        sql: include_str!("../migrations/0007_phase11_knowledge.sql"),
    },
    Migration {
        version: 8,
        name: "evolution_organization",
        sql: include_str!("../migrations/0008_organization.sql"),
    },
    Migration {
        version: 9,
        name: "cognitive_memory",
        sql: include_str!("../migrations/0009_cognitive_memory.sql"),
    },
    Migration {
        version: 10,
        name: "realtime_memory",
        sql: include_str!("../migrations/0010_realtime_memory.sql"),
    },
    Migration {
        version: 11,
        name: "self_learning",
        sql: include_str!("../migrations/0011_self_learning.sql"),
    },
    Migration {
        version: 12,
        name: "notifications",
        sql: include_str!("../migrations/0012_notifications.sql"),
    },
    Migration {
        version: 13,
        name: "memory_quality",
        sql: include_str!("../migrations/0013_memory_quality.sql"),
    },
];

/// Latest schema version known to this build.
pub fn latest_version() -> i64 {
    MIGRATIONS.iter().map(|m| m.version).max().unwrap_or(0)
}

/// One migration that has not been recorded yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMigration {
    pub version: i64,
    pub name: String,
}

/// Read-only view of migration state, used by CLI, MCP and the desktop before
/// anything is changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationStatus {
    pub current_version: i64,
    pub latest_version: i64,
    pub pending: Vec<PendingMigration>,
    /// The vault was written by a newer KHEMNORA than this build.
    pub database_is_newer: bool,
    /// A recorded version is followed by a missing earlier migration.
    pub history_gap: bool,
}

impl MigrationStatus {
    pub fn up_to_date(&self) -> bool {
        self.pending.is_empty() && !self.database_is_newer && !self.history_gap
    }
}

/// Result of running migrations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    pub applied: Vec<i64>,
    pub current_version: i64,
}

fn ensure_migration_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            name       TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn recorded_versions(conn: &Connection) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT version FROM schema_migrations ORDER BY version")?;
    let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn current_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?)
}

fn has_history_gap(recorded: &[i64], migrations: &[Migration]) -> bool {
    let mut gap = false;
    for migration in migrations {
        if recorded.binary_search(&migration.version).is_err() {
            gap = true;
        } else if gap {
            return true;
        }
    }
    false
}

/// Inspect the vault without changing it.
pub fn status(conn: &Connection) -> Result<MigrationStatus> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')",
        [],
        |row| row.get(0),
    )?;
    let recorded = if exists {
        recorded_versions(conn)?
    } else {
        Vec::new()
    };
    let current = recorded.last().copied().unwrap_or(0);
    let latest = latest_version();
    let pending = MIGRATIONS
        .iter()
        .filter(|migration| !recorded.contains(&migration.version))
        .map(|migration| PendingMigration {
            version: migration.version,
            name: migration.name.to_string(),
        })
        .collect();
    Ok(MigrationStatus {
        current_version: current,
        latest_version: latest,
        pending,
        database_is_newer: current > latest,
        history_gap: has_history_gap(&recorded, MIGRATIONS),
    })
}

/// Apply pending migrations in order, each in its own immediate transaction.
///
/// A migration is committed only when its SQL succeeds and the resulting
/// database passes `PRAGMA quick_check` and `PRAGMA foreign_key_check`.
/// A vault written by a newer KHEMNORA, or one with a gap in its migration
/// history, is rejected instead of being silently opened. Rechecking inside
/// the immediate transaction makes two processes migrating one vault safe:
/// the second waits, sees the recorded version and skips it.
pub fn apply(conn: &mut Connection) -> Result<MigrationOutcome> {
    apply_list(conn, MIGRATIONS)
}

fn apply_list(conn: &mut Connection, migrations: &[Migration]) -> Result<MigrationOutcome> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    ensure_migration_table(conn)?;

    let latest = migrations.iter().map(|m| m.version).max().unwrap_or(0);
    let current = current_version(conn)?;
    if current > latest {
        return Err(KhemnoraError::Invalid(format!(
            "vault schema v{current} is newer than this build supports (v{latest}); upgrade KHEMNORA"
        )));
    }
    let recorded = recorded_versions(conn)?;
    if has_history_gap(&recorded, migrations) {
        return Err(KhemnoraError::Invalid(
            "migration history has a gap: a later migration is recorded but an earlier one is missing"
                .to_string(),
        ));
    }

    // Preflight only when a migration is pending: an already current vault
    // pays nothing, and a damaged vault is diagnosed before any write.
    let has_pending = migrations
        .iter()
        .any(|migration| !recorded.contains(&migration.version));
    if has_pending && current > 0 {
        let check: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        if check != "ok" {
            return Err(KhemnoraError::Invalid(format!(
                "refusing to migrate a vault that fails quick_check: {check}"
            )));
        }
    }

    let mut applied = Vec::new();
    for migration in migrations {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
            params![migration.version],
            |row| row.get(0),
        )?;
        if exists {
            tx.commit()?;
            continue;
        }
        tx.execute_batch(migration.sql)?;
        ensure_integrity(&tx, migration.version)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![migration.version, migration.name, now_rfc3339()],
        )?;
        tx.commit()?;
        applied.push(migration.version);
    }

    Ok(MigrationOutcome {
        applied,
        current_version: current_version(conn)?,
    })
}

/// Reject a migration that produced a corrupt or referentially broken schema.
fn ensure_integrity(conn: &Connection, version: i64) -> Result<()> {
    let check: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(KhemnoraError::Invalid(format!(
            "migration v{version} failed SQLite quick_check: {check}"
        )));
    }

    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        let rowid: Option<i64> = row.get(1)?;
        let parent: String = row.get(2)?;
        return Err(KhemnoraError::Invalid(format!(
            "migration v{version} left a foreign-key violation: {table} row {rowid:?} references {parent}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_migrations() -> Vec<Migration> {
        vec![
            Migration {
                version: 1,
                name: "first",
                sql: "CREATE TABLE first_table (id INTEGER PRIMARY KEY);",
            },
            Migration {
                version: 2,
                name: "second",
                sql: "CREATE TABLE second_table (id INTEGER PRIMARY KEY);",
            },
        ]
    }

    #[test]
    fn status_reports_pending_without_writing() {
        let conn = Connection::open_in_memory().unwrap();
        let status = status(&conn).unwrap();
        assert_eq!(status.current_version, 0);
        assert_eq!(status.pending.len(), MIGRATIONS.len());
        assert!(!status.up_to_date());
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'schema_migrations')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!exists, "status must be read-only");
    }

    #[test]
    fn a_failing_migration_rolls_back_its_own_transaction() {
        let mut conn = Connection::open_in_memory().unwrap();
        let mut migrations = test_migrations();
        migrations[1].sql = "CREATE TABLE broken (id INTEGER); \
                             INSERT INTO missing_table VALUES (1);";
        let error = apply_list(&mut conn, &migrations).unwrap_err();
        assert!(error.to_string().contains("missing_table"), "{error}");
        assert_eq!(current_version(&conn).unwrap(), 1);
        let broken: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'broken')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!broken, "partial migration SQL must not survive");
        // The first migration stays applied and a retry is idempotent.
        let outcome = apply_list(&mut conn, &test_migrations()).unwrap();
        assert_eq!(outcome.applied, vec![2]);
        let again = apply_list(&mut conn, &test_migrations()).unwrap();
        assert!(again.applied.is_empty());
    }

    #[test]
    fn a_history_gap_is_rejected_before_writing() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_migration_table(&conn).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (2, 'second', 'now')",
            [],
        )
        .unwrap();
        let error = apply_list(&mut conn, &test_migrations()).unwrap_err();
        assert!(error.to_string().contains("gap"), "{error}");
    }

    #[test]
    fn a_newer_vault_is_rejected() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_migration_table(&conn).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (99, 'future', 'now')",
            [],
        )
        .unwrap();
        let error = apply_list(&mut conn, &test_migrations()).unwrap_err();
        assert!(error.to_string().contains("newer"), "{error}");
    }
}

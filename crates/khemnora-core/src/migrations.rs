use rusqlite::{params, Connection};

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
];

/// Latest schema version known to this build.
pub fn latest_version() -> i64 {
    MIGRATIONS.iter().map(|m| m.version).max().unwrap_or(0)
}

/// Result of running migrations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    pub applied: Vec<i64>,
    pub current_version: i64,
}

/// Apply pending migrations in order, each in its own transaction.
///
/// A migration is committed only when its SQL succeeds and the resulting
/// database passes `PRAGMA quick_check` and `PRAGMA foreign_key_check`.
/// A vault written by a newer KHEMNORA, or one with a gap in its migration
/// history, is rejected instead of being silently opened.
pub fn apply(conn: &mut Connection) -> Result<MigrationOutcome> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            name       TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )?;

    let current_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    let latest = latest_version();
    if current_version > latest {
        return Err(KhemnoraError::Invalid(format!(
            "vault schema v{current_version} is newer than this build supports (v{latest}); upgrade KHEMNORA"
        )));
    }

    let mut recorded = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT version FROM schema_migrations ORDER BY version")?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        for row in rows {
            recorded.push(row?);
        }
    }
    let mut gap = false;
    for migration in MIGRATIONS {
        if recorded.binary_search(&migration.version).is_err() {
            gap = true;
        } else if gap {
            return Err(KhemnoraError::Invalid(format!(
                "migration history has a gap: v{} is recorded but an earlier migration is missing",
                migration.version
            )));
        }
    }

    let mut applied = Vec::new();
    for migration in MIGRATIONS {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
            params![migration.version],
            |row| row.get(0),
        )?;
        if exists {
            continue;
        }

        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql)?;
        ensure_integrity(&tx, migration.version)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![migration.version, migration.name, now_rfc3339()],
        )?;
        tx.commit()?;
        applied.push(migration.version);
    }

    let current_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;

    Ok(MigrationOutcome {
        applied,
        current_version,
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

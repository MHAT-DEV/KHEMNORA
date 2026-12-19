use std::fs;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::error::{KhemnoraError, Result};

/// Write a consistent snapshot of the database to `destination` using `VACUUM INTO`.
///
/// Refuses to overwrite an existing file so a backup can never destroy data.
pub fn backup_database(conn: &Connection, destination: &Path) -> Result<u64> {
    if destination.exists() {
        return Err(KhemnoraError::Conflict(format!(
            "backup destination already exists: {}",
            destination.display()
        )));
    }
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let dest = destination.to_string_lossy().to_string();
    conn.execute("VACUUM INTO ?1", [dest])?;

    let size = fs::metadata(destination)?.len();
    Ok(size)
}

/// Validate that a file is a readable SQLite database with the given schema table.
///
/// The file is opened read-only: verification must never create or modify it.
pub fn verify_backup(path: &Path) -> Result<()> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let ok: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'memories')",
        [],
        |row| row.get(0),
    )?;
    if !ok {
        return Err(KhemnoraError::Invalid(format!(
            "backup does not contain a KHEMNORA schema: {}",
            path.display()
        )));
    }
    let check: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(KhemnoraError::Invalid(format!(
            "backup failed integrity check: {check}"
        )));
    }
    Ok(())
}

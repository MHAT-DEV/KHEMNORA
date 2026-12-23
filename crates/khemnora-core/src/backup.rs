use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

use crate::db::configure_encryption;
use crate::error::{KhemnoraError, Result};
use crate::migrations;

/// Open a database read-only and verify it, applying `key` first when given.
fn open_read_only(path: &Path, key: Option<&[u8; 32]>) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if let Some(key) = key {
        configure_encryption(&conn, key)?;
    }
    Ok(conn)
}

fn verify_path(path: &Path, key: Option<&[u8; 32]>) -> Result<()> {
    // Never let SQLCipher silently ignore a key on a plaintext file, or treat
    // an encrypted file as plaintext.
    let encrypted = looks_encrypted(path)?;
    match key {
        Some(_) if !encrypted => {
            return Err(KhemnoraError::Invalid(format!(
                "{} is not an encrypted database; refusing to verify it with a key",
                path.display()
            )))
        }
        None if encrypted => {
            return Err(KhemnoraError::Permission(format!(
                "{} is encrypted; supply the vault key to verify it",
                path.display()
            )))
        }
        _ => {}
    }
    let conn = open_read_only(path, key)?;
    verify_connection(&conn, path)
}

/// Result of replacing a vault database with a verified backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOutcome {
    /// Snapshot of the vault that was replaced, kept next to it.
    pub preserved: Option<PathBuf>,
    /// Schema version of the restored vault after migrations.
    pub schema_version: i64,
}

/// Removes a temporary file on drop unless it was published or renamed away.
struct TempPath(PathBuf);

impl TempPath {
    fn new(path: PathBuf) -> Self {
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default()
}

/// A unique hidden temporary path next to `destination`, on the same volume so
/// publishing it is a rename or hard link rather than a cross-device copy.
fn unique_temp(destination: &Path, label: &str) -> PathBuf {
    let name = destination
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "vault.db".to_string());
    let mut attempt = 0u32;
    loop {
        let candidate = destination.with_file_name(format!(
            ".{name}.{label}-{}-{}-{attempt}",
            std::process::id(),
            unique_suffix()
        ));
        if !candidate.exists() {
            return candidate;
        }
        attempt += 1;
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Best-effort owner-only permissions for vault and backup files. Windows
/// relies on the profile ACL; Unix modes are set explicitly.
fn restrict_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = fs::metadata(path) {
            let mut permissions = metadata.permissions();
            permissions.set_mode(0o600);
            let _ = fs::set_permissions(path, permissions);
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Publish `temp` at `destination` without ever replacing an existing file.
fn publish_no_clobber(temp: &Path, destination: &Path) -> Result<()> {
    match fs::hard_link(temp, destination) {
        Ok(()) => {
            // The destination now owns the data; the temporary name is stale.
            let _ = fs::remove_file(temp);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(KhemnoraError::Conflict(format!(
                "backup destination already exists: {}",
                destination.display()
            )))
        }
        Err(_) => {
            // Filesystems without hard links: fall back to a checked rename.
            if destination.exists() {
                return Err(KhemnoraError::Conflict(format!(
                    "backup destination already exists: {}",
                    destination.display()
                )));
            }
            fs::rename(temp, destination)?;
            Ok(())
        }
    }
}

/// Write a consistent, verified snapshot of the database to `destination`.
///
/// The snapshot is produced in a hidden temporary file, checked with
/// `PRAGMA integrity_check` and a foreign-key check, then published without
/// overwriting anything. An interrupted backup can therefore never leave a
/// partial file at `destination`, and a stale temporary file never blocks the
/// next attempt.
pub fn backup_database(conn: &Connection, destination: &Path) -> Result<u64> {
    backup_database_keyed(conn, destination, None)
}

/// Encrypted snapshot: the destination connection carries the vault key, so
/// every copied page is written encrypted.
pub fn backup_database_with_key(
    conn: &Connection,
    destination: &Path,
    key: &[u8; 32],
) -> Result<u64> {
    backup_database_keyed(conn, destination, Some(key))
}

pub(crate) fn backup_database_keyed(
    conn: &Connection,
    destination: &Path,
    key: Option<&[u8; 32]>,
) -> Result<u64> {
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

    let temp = TempPath::new(unique_temp(destination, "backup-tmp"));
    match key {
        None => {
            let temp_string = temp.path().to_string_lossy().to_string();
            conn.execute("VACUUM INTO ?1", [temp_string])?;
            restrict_file(temp.path());
            verify_path(temp.path(), None)?;
        }
        Some(key) => {
            let mut destination_conn = Connection::open(temp.path())?;
            configure_encryption(&destination_conn, key)?;
            {
                let backup = rusqlite::backup::Backup::new(conn, &mut destination_conn)?;
                backup.run_to_completion(64, Duration::from_millis(50), None)?;
            }
            verify_connection(&destination_conn, temp.path())?;
            destination_conn.close().map_err(|(_, error)| error)?;
            restrict_file(temp.path());
        }
    }

    fs::OpenOptions::new()
        .write(true)
        .open(temp.path())?
        .sync_all()?;
    publish_no_clobber(temp.path(), destination)?;

    Ok(fs::metadata(destination)?.len())
}

/// Validate that a file is an intact KHEMNORA SQLite database.
///
/// The file is opened read-only: verification must never create or modify it.
pub fn verify_backup(path: &Path) -> Result<()> {
    verify_path(path, None)
}

/// Validate an encrypted backup with its vault key.
pub fn verify_backup_with_key(path: &Path, key: &[u8; 32]) -> Result<()> {
    verify_path(path, Some(key))
}

/// True when a file does not start with the plain SQLite header.
fn looks_encrypted(path: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut header = [0u8; 16];
    let mut file = fs::File::open(path)?;
    let read = file.read(&mut header)?;
    Ok(read == 16 && &header != b"SQLite format 3\0")
}

fn verify_connection(conn: &Connection, path: &Path) -> Result<()> {
    for table in ["memories", "schema_migrations"] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(KhemnoraError::Invalid(format!(
                "backup does not contain a KHEMNORA schema ({table} missing): {}",
                path.display()
            )));
        }
    }

    let check: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(KhemnoraError::Invalid(format!(
            "backup failed integrity check: {check}"
        )));
    }

    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        let rowid: Option<i64> = row.get(1)?;
        let parent: String = row.get(2)?;
        return Err(KhemnoraError::Invalid(format!(
            "backup has a foreign-key violation: {table} row {rowid:?} references {parent}"
        )));
    }
    Ok(())
}

/// Size and schema version of a verified KHEMNORA database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseInfo {
    pub schema_version: i64,
    pub size_bytes: u64,
}

/// Verify a vault or backup and report its schema version and size.
///
/// The file is never modified.
pub fn inspect_database(path: &Path) -> Result<DatabaseInfo> {
    inspect_database_with_key(path, None)
}

/// Verify a vault or backup with an optional key and report version and size.
pub fn inspect_database_with_key(path: &Path, key: Option<&[u8; 32]>) -> Result<DatabaseInfo> {
    verify_path(path, key)?;
    Ok(DatabaseInfo {
        schema_version: schema_version_of(path, key)?,
        size_bytes: fs::metadata(path)?.len(),
    })
}

fn schema_version_of(path: &Path, key: Option<&[u8; 32]>) -> Result<i64> {
    let conn = open_read_only(path, key)?;
    let version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    Ok(version)
}

fn preservation_path(database: &Path) -> PathBuf {
    let stamp = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%S%.3fZ")
        .to_string()
        .replace([':', '.'], "-");
    let name = database
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "khemnora.db".to_string());
    let mut candidate = database.with_file_name(format!("{name}.pre-restore-{stamp}"));
    let mut attempt = 1u32;
    while candidate.exists() {
        candidate = database.with_file_name(format!("{name}.pre-restore-{stamp}-{attempt}"));
        attempt += 1;
    }
    candidate
}

/// Replace the vault database at `database` with a verified backup.
///
/// Safety rules:
/// - the source is fully verified and must not be newer than this build;
/// - an existing vault is moved aside intact (database plus WAL sidecars) and
///   never deleted;
/// - the backup is copied and verified again before the swap;
/// - the restored database is migrated; on failure the previous vault is put
///   back.
///
/// The caller is responsible for explicit user confirmation. This function
/// never deletes the only copy of a vault.
pub fn restore_database(database: &Path, source: &Path) -> Result<RestoreOutcome> {
    restore_database_keyed(database, source, None)
}

/// Restore an encrypted backup with its vault key.
pub fn restore_database_with_key(
    database: &Path,
    source: &Path,
    key: &[u8; 32],
) -> Result<RestoreOutcome> {
    restore_database_keyed(database, source, Some(key))
}

fn restore_database_keyed(
    database: &Path,
    source: &Path,
    key: Option<&[u8; 32]>,
) -> Result<RestoreOutcome> {
    if !source.is_file() {
        return Err(KhemnoraError::NotFound(format!(
            "backup file {}",
            source.display()
        )));
    }
    if source == database {
        return Err(KhemnoraError::Invalid(
            "backup source and vault database are the same file".to_string(),
        ));
    }
    if database.exists() {
        if let (Ok(a), Ok(b)) = (fs::canonicalize(database), fs::canonicalize(source)) {
            if a == b {
                return Err(KhemnoraError::Invalid(
                    "backup source and vault database are the same file".to_string(),
                ));
            }
        }
    }

    verify_path(source, key)?;
    let source_version = schema_version_of(source, key)?;
    let latest = migrations::latest_version();
    if source_version > latest {
        return Err(KhemnoraError::Invalid(format!(
            "backup schema v{source_version} is newer than this build supports (v{latest}); upgrade KHEMNORA first"
        )));
    }

    if let Some(parent) = database.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let wal = sidecar(database, "-wal");
    let shm = sidecar(database, "-shm");
    let mut preserved = None;

    if database.exists() {
        // Fold the WAL into the main file when possible, and refuse to continue
        // while another connection holds the vault. A corrupt database that
        // cannot be checkpointed is still preserved intact and replaced.
        if let Ok(conn) = Connection::open(database) {
            // A keyed checkpoint needs the key; an unreadable/corrupt vault is
            // still preserved below.
            if looks_encrypted(database).unwrap_or(false) {
                if let Some(key) = key {
                    let _ = configure_encryption(&conn, key);
                }
            }
            match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            }) {
                Ok((0, log, checkpointed)) if log == checkpointed => {}
                Ok(_) => {
                    return Err(KhemnoraError::Conflict(
                        "vault is in use by another connection; close every KHEMNORA process and retry the restore"
                            .to_string(),
                    ));
                }
                // Corrupt or unreadable: keep the raw files for the rollback below.
                Err(_) => {}
            }
        }

        // SQLite removes the shared-memory file when the last connection
        // closes. If it is still here, another process has the vault open.
        if shm.exists() {
            return Err(KhemnoraError::Conflict(
                "vault is in use by another connection; close every KHEMNORA process and retry the restore"
                    .to_string(),
            ));
        }

        let snapshot = preservation_path(database);
        let snapshot_wal = sidecar(&snapshot, "-wal");
        let snapshot_shm = sidecar(&snapshot, "-shm");
        fs::rename(database, &snapshot).map_err(|err| match err.kind() {
            std::io::ErrorKind::PermissionDenied => KhemnoraError::Conflict(format!(
                "vault is in use by another process; close every KHEMNORA process and retry the restore ({err})"
            )),
            _ => KhemnoraError::Io(err),
        })?;

        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let moved_ok = (|| -> Result<()> {
            if wal.exists() {
                fs::rename(&wal, &snapshot_wal)?;
                moved.push((wal.clone(), snapshot_wal.clone()));
            }
            if shm.exists() {
                fs::rename(&shm, &snapshot_shm)?;
                moved.push((shm.clone(), snapshot_shm.clone()));
            }
            Ok(())
        })();
        if let Err(err) = moved_ok {
            for (from, to) in moved.iter().rev() {
                let _ = fs::rename(to, from);
            }
            let _ = fs::rename(&snapshot, database);
            return Err(err);
        }
        preserved = Some(snapshot);
    } else {
        // No main database: stray WAL/SHM files must not be applied to the
        // restored copy.
        for path in [&wal, &shm] {
            if path.exists() {
                return Err(KhemnoraError::Conflict(format!(
                    "vault sidecar {} exists without a database; remove it or restore into a clean directory",
                    path.display()
                )));
            }
        }
    }

    let temp = TempPath::new(unique_temp(database, "restore-tmp"));
    let restored = (|| -> Result<i64> {
        fs::copy(source, temp.path())?;
        if key.is_some() {
            restrict_file(temp.path());
        }
        verify_path(temp.path(), key)?;
        fs::OpenOptions::new()
            .write(true)
            .open(temp.path())?
            .sync_all()?;

        // Publish the verified copy over the (already preserved) vault.
        fs::rename(temp.path(), database)?;

        let mut conn = Connection::open(database)?;
        if let Some(key) = key {
            configure_encryption(&conn, key)?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let outcome = migrations::apply(&mut conn)?;
        Ok(outcome.current_version)
    })();

    match restored {
        Ok(schema_version) => Ok(RestoreOutcome {
            preserved,
            schema_version,
        }),
        Err(err) => {
            // The restored copy is unusable: put the preserved vault back.
            let _ = fs::remove_file(database);
            let _ = fs::remove_file(&wal);
            let _ = fs::remove_file(&shm);
            let rollback = match &preserved {
                Some(path) => {
                    let snapshot_wal = sidecar(path, "-wal");
                    let snapshot_shm = sidecar(path, "-shm");
                    let restored = fs::rename(path, database);
                    if snapshot_wal.exists() {
                        let _ = fs::rename(&snapshot_wal, &wal);
                    }
                    if snapshot_shm.exists() {
                        let _ = fs::rename(&snapshot_shm, &shm);
                    }
                    restored
                }
                None => Ok(()),
            };
            match rollback {
                Ok(()) => Err(KhemnoraError::Invalid(format!(
                    "restore failed and the previous vault was put back: {err}"
                ))),
                Err(rollback_err) => Err(KhemnoraError::Invalid(format!(
                    "restore failed ({err}) and rollback also failed ({rollback_err}); the previous vault is at {}",
                    preserved
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_default()
                ))),
            }
        }
    }
}

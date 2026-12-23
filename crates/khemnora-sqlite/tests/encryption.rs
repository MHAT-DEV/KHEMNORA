//! Proves the compiled amalgamation really encrypts: a keyed database has no
//! plaintext SQLite header, the wrong key cannot read it and the right key can.

use rusqlite::Connection;

const KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const WRONG_KEY_HEX: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

fn keyed(path: &std::path::Path, key_hex: &str) -> Connection {
    let conn = Connection::open(path).expect("open database");
    // SQLCipher-compatible settings, applied before the key.
    conn.execute_batch("PRAGMA cipher = 'sqlcipher'; PRAGMA legacy = 4;")
        .expect("cipher settings");
    conn.execute_batch(&format!("PRAGMA key = \"x'{key_hex}'\";"))
        .expect("set key");
    conn
}

/// `rusqlite::version()` asks the linked C library, so this is runtime
/// evidence, not the version declared by a Rust dependency.
#[test]
fn linked_sqlite_is_new_enough_for_cve_2026_119375() {
    fn parse(version: &str) -> (u32, u32, u32) {
        let mut parts = version.split('.').map(|part| {
            part.chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(0)
        });
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    }

    let version = rusqlite::version();
    assert!(
        parse(version) >= (3, 54, 0),
        "linked SQLite {version} is older than the 3.54.0 fix for CVE-2026-119375"
    );
}

#[test]
fn rekey_converts_plaintext_to_encrypted_and_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("vault.db");
    {
        let conn = Connection::open(&path).expect("open plain");
        conn.execute_batch(
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);
             INSERT INTO notes (body) VALUES ('rekey me'), ('second row');",
        )
        .expect("write plain");
        // Encrypt the open plaintext database in place with the same cipher
        // settings the keyed opener uses.
        conn.execute_batch(&format!(
            "PRAGMA cipher = 'sqlcipher'; PRAGMA legacy = 4; PRAGMA rekey = \"x'{KEY_HEX}'\";"
        ))
        .expect("rekey to encrypted");
    }
    let raw = std::fs::read(&path).expect("read encrypted");
    assert_ne!(&raw[..16], b"SQLite format 3\0");
    {
        let conn = keyed(&path, KEY_HEX);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .expect("read with key");
        assert_eq!(count, 2);
        // Decrypt back to a plaintext database.
        conn.execute_batch("PRAGMA rekey = '';")
            .expect("rekey to plaintext");
    }
    let raw = std::fs::read(&path).expect("read plaintext");
    assert_eq!(&raw[..16], b"SQLite format 3\0");
    let conn = Connection::open(&path).expect("open plaintext");
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
        .expect("read plaintext");
    assert_eq!(count, 2);
}

#[test]
fn sqlcipher_compatible_encryption_round_trips_and_rejects_wrong_keys() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("vault.db");

    {
        let conn = keyed(&path, KEY_HEX);
        conn.execute_batch(
            "CREATE TABLE secrets (id INTEGER PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO secrets (value) VALUES ('khemnora encrypted page');",
        )
        .expect("write encrypted data");
    }

    let raw = std::fs::read(&path).expect("read database bytes");
    assert!(raw.len() > 16);
    assert_ne!(
        &raw[..16],
        b"SQLite format 3\0",
        "encrypted database still has a plaintext SQLite header"
    );
    assert!(
        !raw.windows(20).any(|w| w == b"khemnora encrypted p"),
        "plaintext leaked into the encrypted file"
    );

    let wrong = keyed(&path, WRONG_KEY_HEX);
    let wrong_result: Result<i64, _> =
        wrong.query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0));
    assert!(wrong_result.is_err(), "wrong key opened the vault");

    let right = keyed(&path, KEY_HEX);
    let value: String = right
        .query_row("SELECT value FROM secrets WHERE id = 1", [], |row| {
            row.get(0)
        })
        .expect("read with the right key");
    assert_eq!(value, "khemnora encrypted page");
    let check: String = right
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity check");
    assert_eq!(check, "ok");
}

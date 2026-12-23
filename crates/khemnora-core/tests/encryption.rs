//! Encrypted store, backup, restore and key-rotation tests.

use khemnora_core::backup::{restore_database_with_key, verify_backup, verify_backup_with_key};
use khemnora_core::{MemoryKind, NewMemory, Store};
use tempfile::TempDir;

const KEY: [u8; 32] = [1u8; 32];
const OTHER_KEY: [u8; 32] = [2u8; 32];

fn plaintext_header(path: &std::path::Path) -> bool {
    std::fs::read(path)
        .map(|bytes| bytes.starts_with(b"SQLite format 3\0"))
        .unwrap_or(false)
}

#[test]
fn encrypted_store_round_trips_and_rejects_wrong_keys() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let id = {
        let mut store = Store::open_with_key(&path, &KEY).expect("open encrypted");
        store.migrate().expect("migrate");
        store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "sealed"), "test")
            .expect("memory")
            .id
    };
    assert!(!plaintext_header(&path), "database is not encrypted");

    assert!(
        Store::open(&path).is_err(),
        "an encrypted vault opened without a key"
    );
    assert!(
        Store::open_with_key(&path, &OTHER_KEY).is_err(),
        "a wrong key opened the vault"
    );

    let store = Store::open_with_key(&path, &KEY).expect("reopen encrypted");
    let memory = store.get_memory(&id).expect("read").expect("memory exists");
    assert_eq!(memory.content, "sealed");
    assert!(store.is_encrypted());
}

#[test]
fn a_key_cannot_be_silently_ignored_for_a_plaintext_vault() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    {
        let mut store = Store::open(&path).expect("open plaintext");
        store.migrate().expect("migrate");
        store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "plain"), "test")
            .expect("memory");
    }
    assert!(
        Store::open_with_key(&path, &KEY).is_err(),
        "plaintext vault accepted a key"
    );
    // The refusal did not damage or encrypt the original.
    assert!(plaintext_header(&path));
    let store = Store::open(&path).expect("still plaintext");
    assert_eq!(store.stats().expect("stats").memories_total, 1);
}

#[test]
fn a_plaintext_backup_is_never_verified_with_a_key() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let backup_path = dir.path().join("plain-backup.db");
    let store = {
        let mut store = Store::open(&path).expect("open plaintext");
        store.migrate().expect("migrate");
        store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "plain"), "test")
            .expect("memory");
        store
    };
    store.backup(&backup_path).expect("plaintext backup");
    verify_backup(&backup_path).expect("plaintext verify");
    assert!(
        verify_backup_with_key(&backup_path, &KEY).is_err(),
        "a key was silently accepted for a plaintext backup"
    );
}

#[test]
fn encrypted_backups_verify_only_with_the_right_key_and_restore() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let backup_path = dir.path().join("backup.db");
    let target = dir.path().join("target").join("vault.db");

    let mut store = Store::open_with_key(&path, &KEY).expect("open");
    store.migrate().expect("migrate");
    let id = store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "durable"), "test")
        .expect("memory")
        .id;
    store.backup(&backup_path).expect("backup");
    drop(store);

    assert!(!plaintext_header(&backup_path), "backup is plaintext");
    assert!(
        verify_backup(&backup_path).is_err(),
        "encrypted backup verified without a key"
    );
    assert!(
        verify_backup_with_key(&backup_path, &OTHER_KEY).is_err(),
        "encrypted backup verified with the wrong key"
    );
    verify_backup_with_key(&backup_path, &KEY).expect("verify with the right key");

    let outcome = restore_database_with_key(&target, &backup_path, &KEY).expect("restore");
    assert_eq!(
        outcome.schema_version,
        khemnora_core::migrations::latest_version()
    );
    let restored = Store::open_with_key(&target, &KEY).expect("open restored");
    assert_eq!(
        restored.get_memory(&id).expect("read").unwrap().content,
        "durable"
    );
}

#[test]
fn corrupted_encrypted_backup_is_rejected_and_the_vault_stays_usable() {
    let dir = TempDir::new().expect("tempdir");
    let source_path = dir.path().join("source.db");
    let backup_path = dir.path().join("backup.db");
    let target_path = dir.path().join("target").join("vault.db");

    let mut source = Store::open_with_key(&source_path, &KEY).expect("open source");
    source.migrate().expect("migrate source");
    source
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "survives"), "test")
        .expect("memory");
    source.backup(&backup_path).expect("backup");
    drop(source);

    let mut target = Store::open_with_key(&target_path, &KEY).expect("open target");
    target.migrate().expect("migrate target");
    let target_id = target
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "must stay"), "test")
        .expect("target memory")
        .id;
    drop(target);

    // Flip one byte in the encrypted payload, after the header. The file is
    // still the right size but no longer decrypts or passes integrity.
    let mut bytes = std::fs::read(&backup_path).expect("read backup");
    let index = bytes.len() / 2;
    bytes[index] ^= 0xff;
    std::fs::write(&backup_path, &bytes).expect("write corrupted backup");

    assert!(
        verify_backup_with_key(&backup_path, &KEY).is_err(),
        "corrupted encrypted backup verified"
    );
    assert!(
        restore_database_with_key(&target_path, &backup_path, &KEY).is_err(),
        "corrupted encrypted backup restored"
    );

    let target = Store::open_with_key(&target_path, &KEY).expect("target still opens");
    assert!(target.get_memory(&target_id).expect("read").is_some());
    assert_eq!(target.quick_check().expect("quick check"), "ok");
}

#[test]
fn rekey_preserves_all_data_and_retires_the_old_key() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let id = {
        let mut store = Store::open_with_key(&path, &KEY).expect("open");
        store.migrate().expect("migrate");
        let memory = store
            .create_memory(&NewMemory::new(MemoryKind::Project, "rotate me"), "test")
            .expect("memory");
        store.rekey(&OTHER_KEY).expect("rekey");
        memory.id
    };
    assert!(Store::open_with_key(&path, &KEY).is_err(), "old key works");
    let store = Store::open_with_key(&path, &OTHER_KEY).expect("new key");
    assert!(store.get_memory(&id).expect("read").is_some());
    assert_eq!(store.quick_check().expect("quick check"), "ok");
}

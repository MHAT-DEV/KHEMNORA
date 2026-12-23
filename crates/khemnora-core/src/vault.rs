//! Vault encryption, key lifecycle and migration.
//!
//! The database key never lives in configuration. A random root secret is
//! wrapped by a master key (kept in the OS credential store) and by a
//! user-held recovery key. The SQLCipher-compatible database key and the audit
//! checkpoint key are derived from that root secret with domain separation, so
//! rotating the master or recovery key is a small envelope rewrite rather than
//! a database rewrite.
//!
//! Threat model and guarantees are documented in `SECURITY.md` and
//! `docs/ENCRYPTION.md`.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::backup;
use crate::config::{Config, DATABASE_FILE_NAME};
use crate::db::{configure_encryption, Store};
use crate::error::{KhemnoraError, Result};
use crate::migrations;
use crate::now_rfc3339;

type HmacSha256 = Hmac<Sha256>;

/// Envelope file that records wrapped key material next to the database.
pub const KEY_ENVELOPE_FILE: &str = "khemnora.key";
/// Envelope written before the encrypted database is published.
pub const PENDING_KEY_ENVELOPE_FILE: &str = "khemnora.key.pending";
/// Environment variable carrying the master key (hex) for headless use.
pub const MASTER_KEY_ENV: &str = "KHEMNORA_MASTER_KEY";
/// Environment variable carrying the recovery key (hex or grouped hex).
pub const RECOVERY_KEY_ENV: &str = "KHEMNORA_RECOVERY_KEY";
/// Plain SQLite header; an encrypted database never starts with it.
pub const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

const ENVELOPE_VERSION: u32 = 1;
const WRAP_DOMAIN: &str = "KHEMNORA key wrap v1";
const DB_KEY_LABEL: &[u8] = b"KHEMNORA/db-key/v1";
const AUDIT_KEY_LABEL: &[u8] = b"KHEMNORA/audit-key/v1";

/// A 32-byte secret that zeroizes on drop and never prints itself.
pub struct VaultSecret(Zeroizing<[u8; 32]>);

impl VaultSecret {
    pub fn generate() -> Result<Self> {
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| KhemnoraError::Invalid(format!("random source failed: {error}")))?;
        Ok(Self(Zeroizing::new(bytes)))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn from_hex(value: &str) -> Result<Self> {
        let mut cleaned: String = value
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        let mut bytes = hex::decode(&cleaned)
            .map_err(|_| KhemnoraError::Invalid("key is not valid hexadecimal".to_string()))?;
        cleaned.zeroize();
        if bytes.len() != 32 {
            bytes.zeroize();
            return Err(KhemnoraError::Invalid(format!(
                "key must be 32 bytes (64 hex characters), got {} bytes",
                bytes.len()
            )));
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        bytes.zeroize();
        Ok(Self(Zeroizing::new(key)))
    }

    pub fn to_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(self.0.as_slice()))
    }

    /// Database key, domain-separated from the root secret.
    pub fn db_key(&self) -> Zeroizing<[u8; 32]> {
        self.derive(DB_KEY_LABEL)
    }

    /// Audit checkpoint key, domain-separated from the database key.
    pub fn audit_key(&self) -> Zeroizing<[u8; 32]> {
        self.derive(AUDIT_KEY_LABEL)
    }

    fn derive(&self, label: &[u8]) -> Zeroizing<[u8; 32]> {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(self.0.as_slice())
            .expect("HMAC accepts any key length");
        mac.update(label);
        let mut output = mac.finalize().into_bytes();
        let mut key = [0u8; 32];
        key.copy_from_slice(&output);
        output.as_mut_slice().zeroize();
        Zeroizing::new(key)
    }

    fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for VaultSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultSecret(<redacted>)")
    }
}

/// One AES-256-GCM wrapped copy of the root secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyWrap {
    pub nonce: String,
    pub ciphertext: String,
}

/// Versioned key envelope stored next to the vault database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultKeyEnvelope {
    pub version: u32,
    pub vault_id: String,
    /// Identifier of the OS credential entry holding the current master key.
    pub master_key_id: String,
    pub created_at: String,
    pub updated_at: String,
    pub wraps: BTreeMap<String, KeyWrap>,
}

impl VaultKeyEnvelope {
    pub fn path(vault_dir: &Path) -> PathBuf {
        vault_dir.join(KEY_ENVELOPE_FILE)
    }

    pub fn pending_path(vault_dir: &Path) -> PathBuf {
        vault_dir.join(PENDING_KEY_ENVELOPE_FILE)
    }

    pub fn exists(vault_dir: &Path) -> bool {
        Self::path(vault_dir).is_file()
    }

    pub fn load(vault_dir: &Path) -> Result<Self> {
        Self::load_file(&Self::path(vault_dir))
    }

    /// Parse and validate one envelope file without assuming its name.
    pub fn load_file(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|error| {
            KhemnoraError::Config(format!(
                "cannot read key envelope {}: {error}",
                path.display()
            ))
        })?;
        let envelope: Self = serde_json::from_str(&text).map_err(|error| {
            KhemnoraError::Config(format!("invalid key envelope {}: {error}", path.display()))
        })?;
        if envelope.version != ENVELOPE_VERSION {
            return Err(KhemnoraError::Config(format!(
                "key envelope version {} is not supported (expected {ENVELOPE_VERSION})",
                envelope.version
            )));
        }
        if !envelope.wraps.contains_key("master") || !envelope.wraps.contains_key("recovery") {
            return Err(KhemnoraError::Config(format!(
                "key envelope {} is incomplete",
                path.display()
            )));
        }
        Ok(envelope)
    }

    /// Atomically replace the envelope, fsyncing the file before the rename.
    pub fn save(&self, vault_dir: &Path) -> Result<()> {
        fs::create_dir_all(vault_dir)?;
        let path = Self::path(vault_dir);
        let temp = path.with_extension("key.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|error| {
            KhemnoraError::Config(format!("cannot serialize envelope: {error}"))
        })?;
        write_private(&temp, &text)?;
        fs::rename(&temp, &path)?;
        sync_parent(&path);
        Ok(())
    }

    /// Write the migration envelope without activating it. The caller must
    /// promote it only after the encrypted database is verified.
    pub fn save_pending(&self, vault_dir: &Path) -> Result<PathBuf> {
        fs::create_dir_all(vault_dir)?;
        let path = Self::pending_path(vault_dir);
        let text = serde_json::to_string_pretty(self).map_err(|error| {
            KhemnoraError::Config(format!("cannot serialize envelope: {error}"))
        })?;
        write_private(&path, &text)?;
        sync_parent(&path);
        Ok(path)
    }
}

/// Create a file with owner-only permissions from the first byte, then fsync.
fn write_private(path: &Path, contents: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        fs::write(path, contents)?;
        fs::OpenOptions::new().write(true).open(path)?.sync_all()?;
    }
    restrict_permissions(path)?;
    Ok(())
}

/// Best-effort directory fsync after a rename. Windows has no portable
/// directory handle here, so it is a no-op and documented.
fn sync_parent(path: &Path) {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            if let Ok(directory) = fs::File::open(parent) {
                let _ = directory.sync_all();
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn restrict_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(path, permissions)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn derive_wrap_key(kek: &[u8; 32], vault_id: &str, kind: &str) -> Zeroizing<[u8; 32]> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(kek).expect("HMAC accepts any key length");
    mac.update(format!("{WRAP_DOMAIN}|{vault_id}|{kind}").as_bytes());
    let mut output = mac.finalize().into_bytes();
    let mut key = [0u8; 32];
    key.copy_from_slice(&output);
    output.as_mut_slice().zeroize();
    Zeroizing::new(key)
}

fn wrap_secret(
    secret: &VaultSecret,
    kek: &[u8; 32],
    vault_id: &str,
    kind: &str,
) -> Result<KeyWrap> {
    let key = derive_wrap_key(kek, vault_id, kind);
    let cipher = Aes256Gcm::new_from_slice(key.as_slice())
        .map_err(|_| KhemnoraError::Invalid("invalid wrapping key".to_string()))?;
    let mut nonce_bytes = [0u8; 12];
    getrandom::getrandom(&mut nonce_bytes)
        .map_err(|error| KhemnoraError::Invalid(format!("random source failed: {error}")))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let aad = format!("{WRAP_DOMAIN}|{vault_id}|{kind}");
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: secret.expose().as_slice(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| KhemnoraError::Invalid("key wrapping failed".to_string()))?;
    Ok(KeyWrap {
        nonce: hex::encode(nonce_bytes),
        ciphertext: hex::encode(ciphertext),
    })
}

fn unwrap_secret(
    wrap: &KeyWrap,
    kek: &[u8; 32],
    vault_id: &str,
    kind: &str,
) -> Result<VaultSecret> {
    let key = derive_wrap_key(kek, vault_id, kind);
    let cipher = Aes256Gcm::new_from_slice(key.as_slice())
        .map_err(|_| KhemnoraError::Invalid("invalid wrapping key".to_string()))?;
    let nonce_bytes = hex::decode(&wrap.nonce)
        .map_err(|_| KhemnoraError::Invalid("invalid key envelope nonce".to_string()))?;
    if nonce_bytes.len() != 12 {
        return Err(KhemnoraError::Invalid(
            "invalid key envelope nonce length".to_string(),
        ));
    }
    let ciphertext = hex::decode(&wrap.ciphertext)
        .map_err(|_| KhemnoraError::Invalid("invalid key envelope ciphertext".to_string()))?;
    let aad = format!("{WRAP_DOMAIN}|{vault_id}|{kind}");
    let plaintext = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| {
                KhemnoraError::Permission(
                    "vault unlock failed: the supplied key is not valid for this vault".to_string(),
                )
            })?,
    );
    if plaintext.len() != 32 {
        return Err(KhemnoraError::Invalid(
            "unwrapped vault secret has the wrong length".to_string(),
        ));
    }
    let mut bytes = [0u8; 32];
    bytes.copy_from_slice(&plaintext);
    Ok(VaultSecret(Zeroizing::new(bytes)))
}

/// Format a recovery key as uppercase grouped hex for transcription.
pub fn format_recovery_key(key: &VaultSecret) -> String {
    let hex = key.to_hex().to_uppercase();
    hex.as_bytes()
        .chunks(8)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("-")
}

/// Which credential unlocks the vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockSource {
    Master,
    Recovery,
}

/// Result of creating a vault: the recovery key is returned once, never stored.
pub struct CreatedVault {
    pub vault: Vault,
    pub recovery_key: String,
}

/// An unlocked vault: envelope plus the root secret held in zeroizing memory.
pub struct Vault {
    directory: PathBuf,
    envelope: VaultKeyEnvelope,
    secret: VaultSecret,
    source: UnlockSource,
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault")
            .field("directory", &self.directory)
            .field("vault_id", &self.envelope.vault_id)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl Vault {
    /// Create an encrypted vault whose master key is kept in the OS credential store.
    pub fn create(directory: &Path) -> Result<CreatedVault> {
        let master = VaultSecret::generate()?;
        let master_key_id = new_generation();
        save_master_key(&master_key_id, &master)?;
        match Self::create_with_master(directory, &master, &master_key_id) {
            Ok(created) => Ok(created),
            Err(error) => {
                let _ = delete_master_key(&master_key_id);
                Err(error)
            }
        }
    }

    /// Create a vault from an explicit master key. Used by tests and headless
    /// deployments that manage the key themselves; the key is not persisted.
    pub fn create_with_master(
        directory: &Path,
        master: &VaultSecret,
        master_key_id: &str,
    ) -> Result<CreatedVault> {
        if VaultKeyEnvelope::exists(directory) || VaultKeyEnvelope::pending_path(directory).exists()
        {
            return Err(KhemnoraError::Conflict(format!(
                "key material already exists in {}; refusing to replace it",
                directory.display()
            )));
        }
        let (envelope, secret, recovery) = build_envelope(master, master_key_id)?;
        envelope.save(directory)?;
        let recovery_key = format_recovery_key(&recovery);
        Ok(CreatedVault {
            vault: Self {
                directory: directory.to_path_buf(),
                envelope,
                secret,
                source: UnlockSource::Master,
            },
            recovery_key,
        })
    }

    /// Unlock with an explicit master key.
    pub fn open_with_master(directory: &Path, master: &VaultSecret) -> Result<Self> {
        Self::open_with(directory, master, UnlockSource::Master)
    }

    /// Unlock with an explicit recovery key.
    pub fn open_with_recovery(directory: &Path, recovery: &VaultSecret) -> Result<Self> {
        Self::open_with(directory, recovery, UnlockSource::Recovery)
    }

    fn open_with(directory: &Path, key: &VaultSecret, source: UnlockSource) -> Result<Self> {
        let envelope = VaultKeyEnvelope::load(directory)?;
        let kind = match source {
            UnlockSource::Master => "master",
            UnlockSource::Recovery => "recovery",
        };
        let wrap = envelope
            .wraps
            .get(kind)
            .ok_or_else(|| KhemnoraError::Config(format!("key envelope has no `{kind}` wrap")))?;
        let secret = unwrap_secret(wrap, key.expose(), &envelope.vault_id, kind)?;
        Ok(Self {
            directory: directory.to_path_buf(),
            envelope,
            secret,
            source,
        })
    }

    /// Unlock using the environment or the OS credential store.
    pub fn unlock(directory: &Path) -> Result<Self> {
        if !VaultKeyEnvelope::exists(directory)
            && VaultKeyEnvelope::pending_path(directory).exists()
        {
            return Err(KhemnoraError::Conflict(format!(
                "an interrupted encryption migration left {}; run `khem vault recover`",
                PENDING_KEY_ENVELOPE_FILE
            )));
        }
        if let Some(recovery) = recovery_key_from_environment()? {
            return Self::open_with_recovery(directory, &recovery);
        }
        if let Some(master) = master_key_from_environment()? {
            return Self::open_with_master(directory, &master);
        }
        let envelope = VaultKeyEnvelope::load(directory)?;
        let master = load_master_key(&envelope.master_key_id)?.ok_or_else(|| {
            KhemnoraError::Permission(format!(
                "vault is locked: no master key in the OS credential store and neither {MASTER_KEY_ENV} nor {RECOVERY_KEY_ENV} is set"
            ))
        })?;
        Self::open_with_master(directory, &master)
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn envelope(&self) -> &VaultKeyEnvelope {
        &self.envelope
    }

    pub fn source(&self) -> UnlockSource {
        self.source
    }

    pub fn db_key(&self) -> Zeroizing<[u8; 32]> {
        self.secret.db_key()
    }

    pub fn audit_key(&self) -> Zeroizing<[u8; 32]> {
        self.secret.audit_key()
    }

    /// Open the vault database with the derived key.
    pub fn open_store(&self, database: &Path) -> Result<Store> {
        Store::open_with_key(database, &self.db_key())
    }

    /// Replace the master key, keeping the same root secret and recovery wrap.
    pub fn rotate_master(&mut self) -> Result<()> {
        let master = VaultSecret::generate()?;
        let new_id = new_generation();
        save_master_key(&new_id, &master)?;
        let old_id = self.envelope.master_key_id.clone();
        if let Err(error) = self.rotate_master_wraps(&master, &new_id) {
            let _ = delete_master_key(&new_id);
            return Err(error);
        }
        // The envelope and its directory are fsynced before this point.
        let _ = delete_master_key(&old_id);
        Ok(())
    }

    /// Rewrap the root secret under `master` without touching the credential
    /// store. Split out so the rotation logic is testable headlessly.
    fn rotate_master_wraps(&mut self, master: &VaultSecret, new_id: &str) -> Result<()> {
        let wrapped = wrap_secret(
            &self.secret,
            master.expose(),
            &self.envelope.vault_id,
            "master",
        )?;
        let old_id = self.envelope.master_key_id.clone();
        let old_wrap = self.envelope.wraps.insert("master".to_string(), wrapped);
        self.envelope.master_key_id = new_id.to_string();
        self.envelope.updated_at = now_rfc3339();
        if let Err(error) = self.envelope.save(&self.directory) {
            self.envelope.master_key_id = old_id;
            match old_wrap {
                Some(wrap) => {
                    self.envelope.wraps.insert("master".to_string(), wrap);
                }
                None => {
                    self.envelope.wraps.remove("master");
                }
            }
            return Err(error);
        }
        Ok(())
    }

    /// Issue a new recovery key. The previous recovery key stops working.
    pub fn rotate_recovery(&mut self) -> Result<String> {
        let recovery = VaultSecret::generate()?;
        let wrapped = wrap_secret(
            &self.secret,
            recovery.expose(),
            &self.envelope.vault_id,
            "recovery",
        )?;
        self.envelope.wraps.insert("recovery".to_string(), wrapped);
        self.envelope.updated_at = now_rfc3339();
        self.envelope.save(&self.directory)?;
        Ok(format_recovery_key(&recovery))
    }
}

fn build_envelope(
    master: &VaultSecret,
    master_key_id: &str,
) -> Result<(VaultKeyEnvelope, VaultSecret, VaultSecret)> {
    let secret = VaultSecret::generate()?;
    let recovery = VaultSecret::generate()?;
    let vault_id = uuid::Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let mut wraps = BTreeMap::new();
    wraps.insert(
        "master".to_string(),
        wrap_secret(&secret, master.expose(), &vault_id, "master")?,
    );
    wraps.insert(
        "recovery".to_string(),
        wrap_secret(&secret, recovery.expose(), &vault_id, "recovery")?,
    );
    Ok((
        VaultKeyEnvelope {
            version: ENVELOPE_VERSION,
            vault_id,
            master_key_id: master_key_id.to_string(),
            created_at: now.clone(),
            updated_at: now,
            wraps,
        },
        secret,
        recovery,
    ))
}

fn new_generation() -> String {
    let mut bytes = [0u8; 8];
    // A generation id only distinguishes credential entries; fall back to time.
    if getrandom::getrandom(&mut bytes).is_err() {
        return format!(
            "{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
    }
    hex::encode(bytes)
}

fn master_key_from_environment() -> Result<Option<VaultSecret>> {
    match std::env::var(MASTER_KEY_ENV) {
        Ok(value) if !value.trim().is_empty() => {
            let value = Zeroizing::new(value);
            Ok(Some(VaultSecret::from_hex(&value)?))
        }
        _ => Ok(None),
    }
}

fn recovery_key_from_environment() -> Result<Option<VaultSecret>> {
    match std::env::var(RECOVERY_KEY_ENV) {
        Ok(value) if !value.trim().is_empty() => {
            let value = Zeroizing::new(value);
            Ok(Some(VaultSecret::from_hex(&value)?))
        }
        _ => Ok(None),
    }
}

// ------------------------------------------------------------ master key store

#[cfg(windows)]
mod credential {
    use std::ptr;

    use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn target(generation: &str) -> String {
        format!("KHEMNORA/vault/{generation}")
    }

    pub fn save(target: &str, secret: &[u8]) -> std::io::Result<()> {
        let target = wide(target);
        let mut blob = secret.to_vec();
        let credential = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_ptr() as *mut u16,
            Comment: ptr::null_mut(),
            LastWritten: windows_sys::Win32::Foundation::FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: ptr::null_mut(),
        };
        let ok = unsafe { CredWriteW(&credential, 0) };
        blob.zeroize();
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn load(target: &str) -> std::io::Result<Option<Vec<u8>>> {
        let target = wide(target);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                return Ok(None);
            }
            return Err(error);
        }
        let value = unsafe {
            let borrowed = &*credential;
            let bytes = std::slice::from_raw_parts(
                borrowed.CredentialBlob,
                borrowed.CredentialBlobSize as usize,
            )
            .to_vec();
            CredFree(credential as *const _);
            bytes
        };
        Ok(Some(value))
    }

    pub fn delete(target: &str) -> std::io::Result<bool> {
        let target = wide(target);
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                return Ok(false);
            }
            return Err(error);
        }
        Ok(true)
    }

    use zeroize::Zeroize;
}

#[cfg(not(windows))]
fn key_file_path(generation: &str) -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir)
        .join("KHEMNORA")
        .join("keys");
    Ok(base.join(format!("{generation}.key")))
}

/// Persist the master key in the OS credential store.
pub fn save_master_key(generation: &str, key: &VaultSecret) -> Result<()> {
    #[cfg(windows)]
    {
        credential::save(&credential::target(generation), key.expose()).map_err(|error| {
            KhemnoraError::Config(format!(
                "cannot store master key in Credential Manager: {error}"
            ))
        })
    }
    #[cfg(not(windows))]
    {
        let path = key_file_path(generation)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("tmp");
        write_private(&temp, &key.to_hex())?;
        fs::rename(&temp, &path)?;
        sync_parent(&path);
        Ok(())
    }
}

/// Load the master key from the OS credential store, if present.
pub fn load_master_key(generation: &str) -> Result<Option<VaultSecret>> {
    #[cfg(windows)]
    {
        match credential::load(&credential::target(generation)).map_err(|error| {
            KhemnoraError::Config(format!(
                "cannot read master key from Credential Manager: {error}"
            ))
        })? {
            Some(mut bytes) => {
                if bytes.len() != 32 {
                    bytes.zeroize();
                    return Err(KhemnoraError::Config(
                        "stored master key has the wrong length".to_string(),
                    ));
                }
                let mut key = [0u8; 32];
                key.copy_from_slice(&bytes);
                bytes.zeroize();
                Ok(Some(VaultSecret::from_bytes(key)))
            }
            None => Ok(None),
        }
    }
    #[cfg(not(windows))]
    {
        let path = key_file_path(generation)?;
        if !path.is_file() {
            return Ok(None);
        }
        let text = fs::read_to_string(&path)?;
        Ok(Some(VaultSecret::from_hex(&text)?))
    }
}

/// Remove a master key after a successful rotation.
pub fn delete_master_key(generation: &str) -> Result<()> {
    #[cfg(windows)]
    {
        credential::delete(&credential::target(generation))
            .map(|_| ())
            .map_err(|error| {
                KhemnoraError::Config(format!("cannot delete old master key: {error}"))
            })
    }
    #[cfg(not(windows))]
    {
        let path = key_file_path(generation)?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

// ------------------------------------------------- user-owned service secrets

/// A variable-length secret for an external service (the user's own account).
///
/// Zeroizing, never printed, and separate from the fixed-size vault keys.
pub struct ServiceSecret(Zeroizing<Vec<u8>>);

impl ServiceSecret {
    pub fn from_text(text: &str) -> Self {
        Self(Zeroizing::new(text.as_bytes().to_vec()))
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// Text form for building an `Authorization` header. Callers must never
    /// log or return it.
    pub fn as_text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl std::fmt::Debug for ServiceSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ServiceSecret(<redacted>)")
    }
}

/// One credential-store entry per external service the user connected.
///
/// These are the user's own identities (for example their Hugging Face
/// account), never vault keys and never agent credentials.
fn service_target(service: &str) -> Result<String> {
    let valid = !service.is_empty()
        && service.len() <= 64
        && service.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '_' | '.')
        });
    if !valid {
        return Err(KhemnoraError::Invalid(
            "service name must be a short lowercase identifier".to_string(),
        ));
    }
    Ok(format!("KHEMNORA/service/{service}"))
}

/// Store a user-owned external-service token in the OS credential store.
pub fn save_service_secret(service: &str, secret: &ServiceSecret) -> Result<()> {
    let target = service_target(service)?;
    #[cfg(windows)]
    {
        credential::save(&target, secret.expose()).map_err(|error| {
            KhemnoraError::Config(format!(
                "cannot store the {service} credential in Credential Manager: {error}"
            ))
        })
    }
    #[cfg(not(windows))]
    {
        let path = key_file_path(&target)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("tmp");
        write_private(&temporary, &hex::encode(secret.expose()))?;
        fs::rename(&temporary, &path)?;
        sync_parent(&path);
        Ok(())
    }
}

/// Load a user-owned external-service token, if one is connected.
pub fn load_service_secret(service: &str) -> Result<Option<ServiceSecret>> {
    let target = service_target(service)?;
    #[cfg(windows)]
    {
        match credential::load(&target).map_err(|error| {
            KhemnoraError::Config(format!(
                "cannot read the {service} credential from Credential Manager: {error}"
            ))
        })? {
            Some(bytes) => Ok(Some(ServiceSecret::from_bytes(bytes))),
            None => Ok(None),
        }
    }
    #[cfg(not(windows))]
    {
        let path = key_file_path(&target)?;
        if !path.is_file() {
            return Ok(None);
        }
        let text = fs::read_to_string(&path)?;
        let bytes = hex::decode(text.trim()).map_err(|_| {
            KhemnoraError::Invalid(format!("{service} credential file is not valid"))
        })?;
        Ok(Some(ServiceSecret::from_bytes(bytes)))
    }
}

/// Disconnect a user-owned external service. Returns whether one existed.
pub fn delete_service_secret(service: &str) -> Result<bool> {
    let target = service_target(service)?;
    #[cfg(windows)]
    {
        credential::delete(&target).map_err(|error| {
            KhemnoraError::Config(format!("cannot delete the {service} credential: {error}"))
        })
    }
    #[cfg(not(windows))]
    {
        let path = key_file_path(&target)?;
        if path.exists() {
            fs::remove_file(path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

// -------------------------------------------------------------- open helpers

/// True when the file exists and does not start with the plain SQLite header.
pub fn database_is_encrypted(database: &Path) -> Result<bool> {
    if !database.is_file() {
        return Ok(false);
    }
    let mut header = [0u8; 16];
    use std::io::Read;
    let mut file = fs::File::open(database)?;
    let read = file.read(&mut header)?;
    // A short file (empty or truncated) is not a valid encrypted database;
    // claim nothing about it.
    Ok(read == 16 && &header != SQLITE_HEADER)
}

/// Open the configured vault, unlocking it when a key envelope is present.
///
/// Returns the store and, for encrypted vaults, the unlocked vault so the
/// caller can write audit checkpoints.
///
/// This never creates a vault. A missing database is an error: callers that
/// want a new vault must create it explicitly (`khem init`, the desktop
/// first-launch setup, or [`Vault::create`]) so a plaintext database can never
/// appear as a side effect of opening one.
pub fn open_session(config: &Config) -> Result<(Store, Option<Vault>)> {
    let directory = &config.vault_dir;
    let database = config.database_path();
    if VaultKeyEnvelope::pending_path(directory).exists() && !VaultKeyEnvelope::exists(directory) {
        return Err(KhemnoraError::Conflict(format!(
            "an interrupted encryption migration left {}; run `khem vault recover`",
            PENDING_KEY_ENVELOPE_FILE
        )));
    }
    if VaultKeyEnvelope::exists(directory) {
        if !database.is_file() {
            return Err(KhemnoraError::Conflict(format!(
                "key material exists in {} but the database {} is missing; restore a backup or run `khem vault recover`",
                directory.display(),
                database.display()
            )));
        }
        if !database_is_encrypted(&database)? {
            return Err(KhemnoraError::Conflict(
                "a key envelope exists but the database is plaintext; run `khem vault recover` or inspect the vault before removing anything"
                    .to_string(),
            ));
        }
        let vault = Vault::unlock(directory)?;
        let store = vault.open_store(&database)?;
        Ok((store, Some(vault)))
    } else if database_is_encrypted(&database)? {
        Err(KhemnoraError::Permission(format!(
            "vault database {} is encrypted but {} is missing",
            database.display(),
            VaultKeyEnvelope::path(directory).display()
        )))
    } else if !database.is_file() {
        Err(KhemnoraError::NotFound(format!(
            "no vault database at {}; create a vault first (`khem init` or the desktop first-launch setup)",
            database.display()
        )))
    } else {
        Ok((Store::open(&database)?, None))
    }
}

// ------------------------------------------------------------ vault migration

/// Evidence returned by a completed plaintext-to-encrypted migration.
#[derive(Clone)]
pub struct EncryptionMigration {
    pub database: PathBuf,
    /// Original vault, renamed and never deleted by the migration.
    pub preserved: PathBuf,
    /// Verified plaintext snapshot made before any change.
    pub backup: PathBuf,
    pub schema_version: i64,
    /// Shown once; not stored anywhere.
    pub recovery_key: String,
}

impl fmt::Debug for EncryptionMigration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptionMigration")
            .field("database", &self.database)
            .field("preserved", &self.preserved)
            .field("backup", &self.backup)
            .field("schema_version", &self.schema_version)
            .field("recovery_key", &"<redacted>")
            .finish()
    }
}

/// Evidence returned by an explicit encrypted-to-plaintext conversion.
#[derive(Debug, Clone)]
pub struct DecryptionOutcome {
    pub database: PathBuf,
    /// Encrypted vault, renamed and never deleted.
    pub preserved: PathBuf,
    /// Key envelope, retired and never deleted.
    pub retired_envelope: PathBuf,
    pub schema_version: i64,
}

/// State of a vault directory, used by `khem vault status` and recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultStatus {
    pub database_exists: bool,
    pub database_encrypted: bool,
    pub envelope_exists: bool,
    pub pending_envelope_exists: bool,
    pub checkpoint_exists: bool,
}

pub fn status(directory: &Path) -> Result<VaultStatus> {
    let database = directory.join(DATABASE_FILE_NAME);
    Ok(VaultStatus {
        database_exists: database.is_file(),
        database_encrypted: database_is_encrypted(&database)?,
        envelope_exists: VaultKeyEnvelope::exists(directory),
        pending_envelope_exists: VaultKeyEnvelope::pending_path(directory).is_file(),
        checkpoint_exists: crate::audit::checkpoint_path(directory).is_file(),
    })
}

fn stamp() -> String {
    chrono::Utc::now()
        .format("%Y%m%dT%H%M%S%.3fZ")
        .to_string()
        .replace([':', '.'], "-")
}

fn unique_path(database: &Path, label: &str, extension: &str) -> PathBuf {
    let base = database
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "khemnora.db".to_string());
    let stamp = stamp();
    let mut attempt = 0u32;
    loop {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let candidate =
            database.with_file_name(format!("{base}.{label}-{stamp}{suffix}{extension}"));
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

fn table_counts(conn: &Connection) -> Result<BTreeMap<String, i64>> {
    let names: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    let mut counts = BTreeMap::new();
    for name in names {
        let quoted = name.replace('"', "\"\"");
        let count: i64 =
            conn.query_row(&format!("SELECT COUNT(*) FROM \"{quoted}\""), [], |row| {
                row.get(0)
            })?;
        counts.insert(name, count);
    }
    Ok(counts)
}

fn integrity_ok(conn: &Connection, what: &str) -> Result<()> {
    let check: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(KhemnoraError::Invalid(format!(
            "{what} failed the integrity check: {check}"
        )));
    }
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        let parent: String = row.get(2)?;
        return Err(KhemnoraError::Invalid(format!(
            "{what} has a foreign-key violation: {table} references {parent}"
        )));
    }
    Ok(())
}

/// Check that the vault directory is writable and has room for a backup plus
/// an encrypted copy before a conversion starts.
fn ensure_conversion_capacity(directory: &Path, database: &Path) -> Result<()> {
    let probe = directory.join(format!(".khemnora-write-probe-{}", std::process::id()));
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
            .map_err(|error| {
                KhemnoraError::Permission(format!(
                    "vault directory {} is not writable: {error}",
                    directory.display()
                ))
            })?;
        std::io::Write::write_all(&mut file, b"khemnora")?;
        file.sync_all()?;
    }
    let _ = fs::remove_file(&probe);

    let size = fs::metadata(database)?.len();
    // Peak usage: the verified plaintext backup plus the encrypted copy.
    let required = size.saturating_mul(2).saturating_add(32 * 1024 * 1024);
    if let Some(available) = available_space(directory) {
        if available < required {
            return Err(KhemnoraError::Permission(format!(
                "not enough disk space in {}: about {required} bytes are needed for the backup and encrypted copy, {available} available",
                directory.display()
            )));
        }
    }
    Ok(())
}

/// Free space on the filesystem that holds `path`, when it can be determined.
#[cfg(windows)]
fn available_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0u64;
    // SAFETY: the path is NUL-terminated and the out-pointer is valid for the
    // duration of the call.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

/// Free-space detection is only implemented for Windows. Other platforms
/// still get the write probe; the migration itself fails safely if the disk
/// fills.
#[cfg(not(windows))]
fn available_space(_path: &Path) -> Option<u64> {
    None
}

fn checkpoint_and_verify_plaintext(database: &Path) -> Result<Connection> {
    // A shared-memory file before we connect means another process holds the
    // vault open.
    if sidecar(database, "-shm").exists() {
        return Err(KhemnoraError::Conflict(
            "vault is in use by another connection; close every KHEMNORA process and retry"
                .to_string(),
        ));
    }
    let conn = Connection::open(database)?;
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
                "vault is in use by another connection; close every KHEMNORA process and retry"
                    .to_string(),
            ))
        }
        Err(error) => return Err(error.into()),
    }
    integrity_ok(&conn, "source vault")?;
    Ok(conn)
}

/// Encrypt an existing plaintext vault in place, reversibly until the final
/// swap, keeping both the original and a verified backup.
///
/// When `master` is `None`, a fresh master key is written to the OS credential
/// store. The returned recovery key is the only copy of that wrap: it is never
/// persisted.
pub fn encrypt_existing_vault(
    directory: &Path,
    master: Option<&VaultSecret>,
) -> Result<EncryptionMigration> {
    let database = directory.join(DATABASE_FILE_NAME);
    if VaultKeyEnvelope::exists(directory) {
        return Err(KhemnoraError::Conflict(
            "vault already has a key envelope".to_string(),
        ));
    }
    if VaultKeyEnvelope::pending_path(directory).exists() {
        return Err(KhemnoraError::Conflict(format!(
            "{} exists: an earlier migration was interrupted. Run `khem vault recover` first.",
            PENDING_KEY_ENVELOPE_FILE
        )));
    }
    if !database.is_file() {
        return Err(KhemnoraError::NotFound(format!(
            "vault database {}",
            database.display()
        )));
    }
    if database_is_encrypted(&database)? {
        return Err(KhemnoraError::Conflict(
            "database is already encrypted but has no key envelope".to_string(),
        ));
    }
    fs::create_dir_all(directory)?;
    ensure_conversion_capacity(directory, &database)?;
    let source = checkpoint_and_verify_plaintext(&database)?;
    let source_counts = table_counts(&source)?;

    // Recoverable plaintext snapshot before anything changes.
    let backup_path = unique_path(&database, "pre-encryption", ".backup");
    backup::backup_database(&source, &backup_path)?;

    // Key material: OS credential store unless an explicit master was given.
    let (master, generation) = match master {
        Some(key) => (
            VaultSecret::from_bytes(*key.expose()),
            "explicit".to_string(),
        ),
        None => {
            let key = VaultSecret::generate()?;
            let generation = new_generation();
            save_master_key(&generation, &key)?;
            (key, generation)
        }
    };
    let (envelope, secret, recovery) = build_envelope(&master, &generation)?;
    let recovery_key = format_recovery_key(&recovery);
    let pending = envelope.save_pending(directory)?;
    let db_key = secret.db_key();

    let temp = directory.join(format!("{DATABASE_FILE_NAME}.encrypted-tmp"));
    if temp.exists() {
        return Err(KhemnoraError::Conflict(format!(
            "{} exists: an earlier migration was interrupted. Run `khem vault recover` first.",
            temp.display()
        )));
    }

    let prepared = (|| -> Result<()> {
        // Work on a byte copy of the checkpointed original. An in-place rekey
        // is then safe: an interruption only damages the disposable copy.
        fs::copy(&database, &temp)?;
        let key_hex = hex::encode(*db_key);
        {
            let destination = Connection::open(&temp)?;
            destination.execute_batch("PRAGMA cipher = 'sqlcipher'; PRAGMA legacy = 4;")?;
            destination.execute_batch(&format!("PRAGMA rekey = \"x'{key_hex}'\";"))?;
        }
        let mut destination = Connection::open(&temp)?;
        configure_encryption(&destination, &db_key)?;
        integrity_ok(&destination, "encrypted copy")?;
        // Compare before migrating: the source may be an older schema and
        // migrations legitimately add tables and rows.
        let encrypted_counts = table_counts(&destination)?;
        if encrypted_counts != source_counts {
            return Err(KhemnoraError::Invalid(
                "encrypted copy does not match the source table counts".to_string(),
            ));
        }
        migrations::apply(&mut destination)?;
        destination.close().map_err(|(_, error)| error)?;
        Ok(())
    })();

    if let Err(error) = prepared {
        let _ = fs::remove_file(&temp);
        let _ = fs::rename(
            &pending,
            directory.join(format!("{PENDING_KEY_ENVELOPE_FILE}.failed")),
        );
        return Err(error);
    }
    // Windows cannot rename an open database; the backup and counts are done.
    drop(source);

    // Preserve the original, then publish the encrypted copy and envelope.
    let preserved = unique_path(&database, "pre-encryption", "");
    fs::rename(&database, &preserved)?;
    restrict_permissions(&preserved)?;
    for suffix in ["-wal", "-shm"] {
        let from = sidecar(&database, suffix);
        if from.exists() {
            fs::rename(&from, sidecar(&preserved, suffix))?;
        }
    }

    let active = VaultKeyEnvelope::path(directory);
    let published = (|| -> Result<i64> {
        fs::rename(&temp, &database)?;
        fs::rename(&pending, &active)?;
        let mut store = Store::open_with_key(&database, &db_key)?;
        let outcome = store.migrate()?;
        integrity_ok(&store.conn, "encrypted vault")?;
        Ok(outcome.current_version)
    })();

    match published {
        Ok(schema_version) => Ok(EncryptionMigration {
            database,
            preserved,
            backup: backup_path,
            schema_version,
            recovery_key,
        }),
        Err(error) => {
            // Put the original back; keep every artifact for diagnosis.
            let _ = fs::remove_file(&database);
            let _ = fs::rename(&preserved, &database);
            for suffix in ["-wal", "-shm"] {
                let from = sidecar(&preserved, suffix);
                if from.exists() {
                    let _ = fs::rename(&from, sidecar(&database, suffix));
                }
            }
            if active.exists() {
                let _ = fs::rename(
                    &active,
                    directory.join(format!("{PENDING_KEY_ENVELOPE_FILE}.failed")),
                );
            }
            Err(KhemnoraError::Invalid(format!(
                "encryption failed and the original vault was put back: {error}"
            )))
        }
    }
}

/// What an interrupted migration left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultRecovery {
    /// No migration artifacts were found.
    NothingToDo,
    /// A preserved original was put back in place.
    RestoredOriginal { preserved: PathBuf },
    /// The encrypted database was already published; its envelope was promoted.
    CompletedEncryption,
    /// An envelope without an encrypted database was retired.
    RetiredPendingEnvelope,
    /// Files need a human decision; nothing was changed.
    NeedsAttention { detail: String },
}

/// Recover from a crash during encryption migration.
///
/// It never deletes a database: it either restores the preserved original,
/// promotes the already-written envelope, or reports what it found.
pub fn recover_interrupted(directory: &Path) -> Result<VaultRecovery> {
    let database = directory.join(DATABASE_FILE_NAME);
    let active = VaultKeyEnvelope::path(directory);
    let pending = VaultKeyEnvelope::pending_path(directory);
    let encrypted_tmp = directory.join(format!("{DATABASE_FILE_NAME}.encrypted-tmp"));

    let scan = |prefix: &str| -> Result<Vec<PathBuf>> {
        let mut found: Vec<PathBuf> = fs::read_dir(directory)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .map(|name| {
                        let name = name.to_string_lossy();
                        name.starts_with(prefix) && !name.ends_with(".backup")
                    })
                    .unwrap_or(false)
            })
            .collect();
        found.sort();
        Ok(found)
    };
    let preserved_encryption = scan("khemnora.db.pre-encryption-")?;
    let preserved_decryption = scan("khemnora.db.pre-decryption-")?;

    if !database.exists() {
        if let Some(original) = preserved_encryption.last() {
            if active.exists() {
                return Ok(VaultRecovery::NeedsAttention {
                    detail: format!(
                        "database is missing, a preserved plaintext vault exists at {} and an active \
                         envelope also exists at {}; restore from a backup instead of guessing",
                        original.display(),
                        active.display()
                    ),
                });
            }
            fs::rename(original, &database)?;
            retire_artifact(&pending, "failed")?;
            retire_artifact(&encrypted_tmp, "stale")?;
            return Ok(VaultRecovery::RestoredOriginal {
                preserved: original.clone(),
            });
        }
        return Ok(VaultRecovery::NeedsAttention {
            detail: if preserved_decryption.is_empty() {
                format!(
                    "database {} is missing and no preserved pre-encryption vault exists",
                    database.display()
                )
            } else {
                format!(
                    "database {} is missing but a pre-decryption encrypted copy exists at {}; restore it manually with its key",
                    database.display(),
                    preserved_decryption
                        .last()
                        .map(|path| path.display().to_string())
                        .unwrap_or_default()
                )
            },
        });
    }

    if database_is_encrypted(&database)? {
        if pending.exists() && active.exists() {
            return Ok(VaultRecovery::NeedsAttention {
                detail: format!(
                    "both {} and {} exist; the active envelope is authoritative but the pending \
                     file should be inspected",
                    active.display(),
                    pending.display()
                ),
            });
        }
        if pending.exists() && !active.exists() {
            if let Err(error) = VaultKeyEnvelope::load_file(&pending) {
                return Ok(VaultRecovery::NeedsAttention {
                    detail: format!(
                        "pending envelope {} is not valid ({error}); it was left untouched",
                        pending.display()
                    ),
                });
            }
            fs::rename(&pending, &active)?;
            sync_parent(&active);
            retire_artifact(&encrypted_tmp, "stale")?;
            return Ok(VaultRecovery::CompletedEncryption);
        }
        if !active.exists() {
            return Ok(VaultRecovery::NeedsAttention {
                detail: format!(
                    "{} is encrypted but {} is missing",
                    database.display(),
                    active.display()
                ),
            });
        }
        if !preserved_decryption.is_empty() {
            return Ok(VaultRecovery::NeedsAttention {
                detail: format!(
                    "{} is encrypted and a pre-decryption copy also exists; inspect both before acting",
                    database.display()
                ),
            });
        }
        return Ok(VaultRecovery::NothingToDo);
    }

    if pending.exists() {
        retire_artifact(&pending, "failed")?;
        retire_artifact(&encrypted_tmp, "stale")?;
        return Ok(VaultRecovery::RetiredPendingEnvelope);
    }
    if active.exists() {
        return Ok(VaultRecovery::NeedsAttention {
            detail: format!(
                "database is plaintext but an active envelope remains at {}{}; decide whether to \
                 retire it or restore the encrypted copy",
                active.display(),
                if preserved_decryption.is_empty() {
                    String::new()
                } else {
                    format!(
                        " (a pre-decryption copy exists at {})",
                        preserved_decryption
                            .last()
                            .map(|path| path.display().to_string())
                            .unwrap_or_default()
                    )
                }
            ),
        });
    }
    if encrypted_tmp.exists() {
        return Ok(VaultRecovery::NeedsAttention {
            detail: format!(
                "plaintext database plus leftover {}; inspect it before retrying encryption",
                encrypted_tmp.display()
            ),
        });
    }
    Ok(VaultRecovery::NothingToDo)
}

/// Rename an artifact aside; never deletes it.
fn retire_artifact(path: &Path, label: &str) -> Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "artifact".to_string());
    let target = path.with_file_name(format!("{name}.{label}-{}", stamp()));
    fs::rename(path, &target)?;
    Ok(Some(target))
}

/// Convert an encrypted vault to a plaintext database. The caller must have
/// unlocked the vault and confirmed the data-protection loss explicitly.
pub fn decrypt_vault(vault: &Vault, directory: &Path) -> Result<DecryptionOutcome> {
    let database = directory.join(DATABASE_FILE_NAME);
    if !database.is_file() {
        return Err(KhemnoraError::NotFound(database.display().to_string()));
    }
    let store = vault.open_store(&database)?;
    integrity_ok(&store.conn, "encrypted vault")?;
    let (busy, log, checkpointed) =
        store
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
    if busy != 0 || log != checkpointed {
        return Err(KhemnoraError::Conflict(
            "vault is in use by another connection; close every KHEMNORA process and retry"
                .to_string(),
        ));
    }

    let temp = directory.join(format!("{DATABASE_FILE_NAME}.decrypted-tmp"));
    if temp.exists() {
        return Err(KhemnoraError::Conflict(format!(
            "{} exists from an earlier attempt; move it away first",
            temp.display()
        )));
    }
    // Copy while the exclusive connection is held; the WAL is empty.
    fs::copy(&database, &temp)?;
    drop(store);
    let preserved = unique_path(&database, "pre-decryption", "");
    let retired = directory.join(format!("{KEY_ENVELOPE_FILE}.retired-{}", stamp()));

    // Decrypt the disposable copy, keeping the encrypted database untouched
    // until the plaintext copy has been verified.
    {
        let copy = Connection::open(&temp)?;
        configure_encryption(&copy, &vault.db_key())?;
        integrity_ok(&copy, "encrypted copy")?;
        copy.execute_batch("PRAGMA rekey = '';")?;
    }
    {
        let plain = Connection::open(&temp)?;
        integrity_ok(&plain, "plaintext copy")?;
    }

    fs::rename(&database, &preserved)?;
    for suffix in ["-wal", "-shm"] {
        let from = sidecar(&database, suffix);
        if from.exists() {
            fs::rename(&from, sidecar(&preserved, suffix))?;
        }
    }
    if let Err(error) = fs::rename(&temp, &database) {
        let _ = fs::rename(&preserved, &database);
        return Err(error.into());
    }
    let schema_version = {
        let mut conn = Connection::open(&database)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrations::apply(&mut conn)?.current_version
    };
    fs::rename(VaultKeyEnvelope::path(directory), &retired)?;
    Ok(DecryptionOutcome {
        database,
        preserved,
        retired_envelope: retired,
        schema_version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn master() -> VaultSecret {
        VaultSecret::from_bytes([7u8; 32])
    }

    #[test]
    fn create_unlock_and_wrong_key_rejection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let created =
            Vault::create_with_master(dir.path(), &master(), "test-generation").expect("create");
        assert!(VaultKeyEnvelope::exists(dir.path()));

        let opened = Vault::open_with_master(dir.path(), &master()).expect("unlock");
        assert_eq!(opened.secret.to_hex(), created.vault.secret.to_hex());

        let recovery = VaultSecret::from_hex(
            &created
                .recovery_key
                .chars()
                .filter(|c| *c != '-')
                .collect::<String>(),
        )
        .expect("recovery key parses");
        Vault::open_with_recovery(dir.path(), &recovery).expect("recovery unlock");

        let wrong = VaultSecret::from_bytes([9u8; 32]);
        let error = Vault::open_with_master(dir.path(), &wrong).expect_err("wrong key");
        assert!(error.to_string().contains("not valid"), "{error}");
    }

    #[test]
    fn open_session_never_creates_a_plaintext_vault() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault_dir = dir.path().join("new-install");
        let config = Config::load(Some(vault_dir.clone())).expect("config");

        let error = match open_session(&config) {
            Ok(_) => panic!("opening must not create a vault"),
            Err(error) => error,
        };
        assert!(matches!(error, KhemnoraError::NotFound(_)), "{error}");
        assert!(!vault_dir.join(DATABASE_FILE_NAME).exists());
        assert!(!VaultKeyEnvelope::exists(&vault_dir));
    }

    #[test]
    fn secrets_debug_is_redacted_and_keys_are_separated() {
        let secret = VaultSecret::from_bytes([1u8; 32]);
        assert!(!format!("{secret:?}").contains("01"));
        assert_ne!(secret.db_key().to_vec(), secret.audit_key().to_vec());
        assert_eq!(secret.db_key().to_vec(), secret.db_key().to_vec());
    }

    #[test]
    fn plaintext_vault_migrates_to_encrypted_and_back() {
        use crate::models::{NewDocument, NewEntity, NewMemory, NewRelationship};
        use crate::MemoryKind;

        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join(DATABASE_FILE_NAME);
        let before = {
            let mut store = Store::open(&database).expect("open plaintext");
            store.migrate().expect("migrate");
            store
                .create_memory(&NewMemory::new(MemoryKind::Semantic, "migrate me"), "test")
                .expect("memory");
            store
                .add_document(&NewDocument::new("notes", "source text"), "test")
                .expect("document");
            let a = store
                .create_entity(&NewEntity::new("Alpha", "project"), "test")
                .expect("entity a");
            let b = store
                .create_entity(&NewEntity::new("Beta", "project"), "test")
                .expect("entity b");
            store
                .create_relationship(&NewRelationship::new(&a.id, "related_to", &b.id), "test")
                .expect("relationship");
            store.stats().expect("stats")
        };

        let master = VaultSecret::from_bytes([11u8; 32]);
        let migration = encrypt_existing_vault(dir.path(), Some(&master)).expect("encrypt vault");
        assert!(migration.preserved.is_file());
        assert!(migration.backup.is_file());
        backup::verify_backup(&migration.backup).expect("plaintext backup verifies");
        assert!(database_is_encrypted(&database).expect("header check"));
        assert!(VaultKeyEnvelope::exists(dir.path()));

        let vault = Vault::open_with_master(dir.path(), &master).expect("unlock");
        let after = vault
            .open_store(&database)
            .expect("open encrypted")
            .stats()
            .unwrap();
        assert_eq!(after, before);

        let wrong = VaultSecret::from_bytes([12u8; 32]);
        assert!(Vault::open_with_master(dir.path(), &wrong).is_err());

        let decrypted = decrypt_vault(&vault, dir.path()).expect("decrypt");
        assert!(!database_is_encrypted(&database).expect("header check"));
        assert!(decrypted.preserved.is_file());
        assert!(decrypted.retired_envelope.is_file());
        let restored = Store::open(&database).expect("open plaintext again");
        assert_eq!(restored.stats().expect("stats"), before);
    }

    #[test]
    fn interrupted_migration_can_be_recovered() {
        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join(DATABASE_FILE_NAME);
        {
            let mut store = Store::open(&database).expect("open");
            store.migrate().expect("migrate");
        }
        let master = VaultSecret::from_bytes([13u8; 32]);
        let (envelope, _, _) = build_envelope(&master, "test-generation").expect("envelope");
        envelope.save_pending(dir.path()).expect("pending envelope");
        let preserved = dir.path().join("khemnora.db.pre-encryption-test");
        fs::rename(&database, &preserved).expect("simulate crash after preserve");

        assert_eq!(
            recover_interrupted(dir.path()).expect("recover"),
            VaultRecovery::RestoredOriginal {
                preserved: preserved.clone()
            }
        );
        assert!(database.is_file());
        assert!(!VaultKeyEnvelope::pending_path(dir.path()).exists());
    }

    #[test]
    fn rotation_keeps_data_access_and_retires_the_old_master() {
        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join(DATABASE_FILE_NAME);
        let old = VaultSecret::from_bytes([3u8; 32]);
        let mut created =
            Vault::create_with_master(dir.path(), &old, "old-generation").expect("create");
        let root = created.vault.secret.to_hex();
        let id = {
            let mut store = created.vault.open_store(&database).expect("open");
            store.migrate().expect("migrate");
            store
                .create_memory(
                    &crate::models::NewMemory::new(crate::models::MemoryKind::Semantic, "rotated"),
                    "test",
                )
                .expect("memory")
                .id
        };

        let new = VaultSecret::from_bytes([4u8; 32]);
        created
            .vault
            .rotate_master_wraps(&new, "new-generation")
            .expect("rotate wraps");
        assert_eq!(created.vault.secret.to_hex(), root);
        assert!(
            Vault::open_with_master(dir.path(), &old).is_err(),
            "the old master still unlocks the vault"
        );
        let reopened = Vault::open_with_master(dir.path(), &new).expect("new master unlocks");
        let store = reopened.open_store(&database).expect("open after rotation");
        assert!(store.get_memory(&id).expect("read").is_some());

        let new_recovery = created.vault.rotate_recovery().expect("new recovery");
        assert!(!new_recovery.is_empty());
    }
}

//! Release trust-chain checks for signed updater artifacts.
//!
//! These functions are deliberately independent of Tauri so the release
//! workflow can verify a manifest and its artifacts before anything is
//! published, and so the rejection matrix is covered by ordinary tests.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use minisign_verify::{PublicKey, Signature};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The only download channel an updater artifact may come from.
pub const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/MHAT-DEV/KHEMNORA/releases/download/";

/// True for an HTTPS artifact URL inside the KHEMNORA GitHub release channel.
///
/// This mirrors the desktop updater's manifest restriction: a valid signature
/// proves the bytes, but a manifest must not be able to point users at an
/// unrelated mirror.
pub fn allowed_artifact_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    url.starts_with(RELEASE_DOWNLOAD_PREFIX)
        && !url.contains(char::is_whitespace)
        && !url.contains('\\')
        && !lower.contains("%2f")
        && !lower.contains("%5c")
        && !lower.contains("%00")
        && !url.split('/').any(|segment| matches!(segment, "." | ".."))
}

/// One updater payload that passed verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedArtifact {
    pub platform: String,
    pub url: String,
    pub path: PathBuf,
    pub sha256: String,
}

/// Decode the updater public key stored in `tauri.conf.json`.
///
/// The configuration stores base64 of the minisign public-key file; the
/// second line is the key itself.
pub fn decode_public_key(encoded: &str) -> Result<PublicKey, String> {
    let decoded = STANDARD
        .decode(encoded.trim())
        .map_err(|error| format!("updater public key is not valid base64: {error}"))?;
    let text = String::from_utf8(decoded)
        .map_err(|error| format!("updater public key is not UTF-8: {error}"))?;
    let line = text
        .lines()
        .nth(1)
        .ok_or_else(|| "updater public key is incomplete".to_string())?
        .trim();
    PublicKey::from_base64(line).map_err(|error| format!("invalid updater public key: {error}"))
}

/// The public key embedded in a `tauri.conf.json` document.
pub fn embedded_public_key(config: &Value) -> Result<PublicKey, String> {
    let encoded = config
        .get("plugins")
        .and_then(|plugins| plugins.get("updater"))
        .and_then(|updater| updater.get("pubkey"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "tauri.conf.json has no updater public key".to_string())?;
    decode_public_key(encoded)
}

fn decode_signature(encoded: &str) -> Result<Signature, String> {
    let decoded = STANDARD
        .decode(encoded.trim())
        .map_err(|error| format!("updater signature is not valid base64: {error}"))?;
    let text = String::from_utf8(decoded)
        .map_err(|error| format!("updater signature is not UTF-8: {error}"))?;
    Signature::decode(&text).map_err(|error| format!("invalid updater signature: {error}"))
}

/// The application version bound into a minisign signature's trusted comment.
///
/// Tauri writes `version:<semver>` when `tauri build` (or
/// `tauri signer sign --app-version`) signs an updater artifact. The updater
/// rejects a manifest that announces a different version, so the pre-publish
/// gate must reject it too instead of discovering the mismatch at install time.
pub fn signed_version(signature: &str) -> Option<String> {
    let decoded = STANDARD.decode(signature.trim()).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("trusted comment:"))
        .and_then(|comment| {
            comment
                .split_whitespace()
                .find_map(|field| field.strip_prefix("version:"))
                .map(str::to_string)
        })
}

/// Verify one artifact against its base64 minisign signature.
pub fn verify_artifact(
    public_key: &PublicKey,
    artifact: &[u8],
    signature: &str,
) -> Result<(), String> {
    if signature.trim().is_empty() {
        return Err("artifact has no signature".to_string());
    }
    let signature = decode_signature(signature)?;
    public_key
        .verify(artifact, &signature, false)
        .map_err(|error| format!("updater signature does not verify: {error}"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn file_name(url: &str) -> Option<&str> {
    let name = url.rsplit('/').next().filter(|name| !name.is_empty())?;
    if matches!(name, "." | "..") {
        return None;
    }
    // On Windows a backslash is a path separator even though URLs use '/'.
    // Reject anything that could escape the artifact directory once joined.
    let lower = name.to_ascii_lowercase();
    if name
        .chars()
        .any(|c| c == '\\' || c == ':' || c == '?' || c == '#' || c.is_control())
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%00")
    {
        return None;
    }
    Some(name)
}

/// Resolve an artifact inside `dir` and refuse symlinks or junctions that
/// would make it read a file outside the directory.
fn artifact_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let path = dir.join(name);
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| format!("cannot read updater artifact {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "updater artifact {} is a symlink; refusing to follow it",
            path.display()
        ));
    }
    let dir = std::fs::canonicalize(dir).map_err(|error| {
        format!(
            "cannot resolve artifact directory {}: {error}",
            dir.display()
        )
    })?;
    let resolved = std::fs::canonicalize(&path).map_err(|error| {
        format!(
            "cannot resolve updater artifact {}: {error}",
            path.display()
        )
    })?;
    if !resolved.starts_with(&dir) {
        return Err(format!(
            "updater artifact {} resolves outside {}",
            path.display(),
            dir.display()
        ));
    }
    Ok(path)
}

/// Verify a Tauri `latest.json` manifest and every referenced local artifact.
///
/// `checksums` maps a file name to its expected lowercase SHA-256. When it is
/// supplied every artifact must have an entry; `require_checksums` additionally
/// rejects a call without any checksum source.
pub fn verify_manifest(
    manifest: &Value,
    expected_version: &str,
    artifact_dir: &Path,
    checksums: Option<&BTreeMap<String, String>>,
    require_checksums: bool,
    public_key: &PublicKey,
) -> Result<Vec<SignedArtifact>, String> {
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "update manifest has no version".to_string())?;
    if version != expected_version {
        return Err(format!(
            "update manifest version {version} does not match the release version {expected_version}"
        ));
    }
    if require_checksums && checksums.is_none() {
        return Err("no checksum source was provided".to_string());
    }
    let platforms = manifest
        .get("platforms")
        .and_then(Value::as_object)
        .filter(|platforms| !platforms.is_empty())
        .ok_or_else(|| "update manifest has no platforms".to_string())?;

    let mut verified = Vec::new();
    for (platform, entry) in platforms {
        if !platform.starts_with("windows") {
            continue;
        }
        let entry = entry
            .as_object()
            .ok_or_else(|| format!("platform {platform} is not an object"))?;
        let url = entry
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("platform {platform} has no artifact url"))?;
        if !url.starts_with("https://") {
            return Err(format!("platform {platform} artifact url is not https"));
        }
        if !allowed_artifact_url(url) {
            return Err(format!(
                "platform {platform} artifact url is outside the KHEMNORA release channel"
            ));
        }
        let signature = entry
            .get("signature")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("platform {platform} is unsigned"))?;
        let name = file_name(url)
            .ok_or_else(|| format!("platform {platform} url has an unsafe file name"))?;
        let path = artifact_path(artifact_dir, name)
            .map_err(|error| format!("platform {platform}: {error}"))?;
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("cannot read updater artifact {}: {error}", path.display()))?;
        verify_artifact(public_key, &bytes, signature)?;
        match signed_version(signature) {
            Some(signed) if signed == version => {}
            Some(signed) => {
                return Err(format!(
                    "artifact signature is bound to version {signed}, but the manifest says {version}"
                ));
            }
            None => {
                return Err(format!(
                    "artifact signature for {name} has no signed version; sign with --app-version"
                ));
            }
        }

        let digest = sha256_hex(&bytes);
        if let Some(checksums) = checksums {
            let expected = checksums
                .get(name)
                .ok_or_else(|| format!("no checksum for updater artifact {name}"))?;
            if !expected.eq_ignore_ascii_case(&digest) {
                return Err(format!(
                    "checksum mismatch for {name}: expected {expected}, got {digest}"
                ));
            }
        }
        verified.push(SignedArtifact {
            platform: platform.clone(),
            url: url.to_string(),
            path,
            sha256: digest,
        });
    }
    if verified.is_empty() {
        return Err("update manifest has no Windows artifacts".to_string());
    }
    Ok(verified)
}

/// Parse a `SHA256SUMS.txt` file (`<hex>  <name>` per line).
pub fn parse_checksums(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let digest = parts.next()?;
            let name = parts.next()?.trim_start_matches('*');
            Some((name.to_string(), digest.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_urls_cannot_smuggle_path_separators() {
        let base = "https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.4.20/";
        assert!(allowed_artifact_url(&format!(
            "{base}KHEMNORA_0.4.20_x64-setup.exe"
        )));
        assert!(!allowed_artifact_url(&format!("{base}..\\evil.exe")));
        assert!(!allowed_artifact_url(&format!("{base}..%2fevil.exe")));
        assert!(!allowed_artifact_url(&format!("{base}..%5cevil.exe")));
        assert!(!allowed_artifact_url(&format!("{base}bad%00name.exe")));
        assert!(!allowed_artifact_url(
            "https://github.com/other/KHEMNORA/releases/download/v0.4.20/a.exe"
        ));
        assert!(!allowed_artifact_url(
            "http://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.4.20/a.exe"
        ));
    }

    #[test]
    fn file_names_must_be_plain_names() {
        assert_eq!(
            file_name("https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.4.20/a.msi"),
            Some("a.msi")
        );
        assert_eq!(file_name("https://example.invalid/a/.."), None);
        assert_eq!(file_name("https://example.invalid/a/..\\evil.msi"), None);
        assert_eq!(file_name("https://example.invalid/a/C:evil.msi"), None);
        assert_eq!(
            file_name("https://example.invalid/a/a.msi?download=1"),
            None
        );
        assert_eq!(file_name("https://example.invalid/a/a%2Fb.msi"), None);
    }

    #[test]
    fn artifact_path_stays_inside_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let artifacts = dir.path().join("artifacts");
        std::fs::create_dir_all(&artifacts).unwrap();
        std::fs::write(artifacts.join("update.msi"), b"signed bytes").unwrap();
        assert_eq!(
            artifact_path(&artifacts, "update.msi").unwrap(),
            artifacts.join("update.msi")
        );
    }

    #[test]
    fn artifact_path_refuses_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let artifacts = dir.path().join("artifacts");
        std::fs::create_dir_all(&artifacts).unwrap();
        let outside = dir.path().join("outside.msi");
        std::fs::write(&outside, b"outside").unwrap();
        let link = artifacts.join("update.msi");
        #[cfg(windows)]
        let created = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
        #[cfg(unix)]
        let created = std::os::unix::fs::symlink(&outside, &link).is_ok();
        if !created {
            // Creating symlinks can require a privilege; nothing to prove.
            return;
        }
        let error = artifact_path(&artifacts, "update.msi").unwrap_err();
        assert!(error.contains("symlink"), "{error}");
    }
}

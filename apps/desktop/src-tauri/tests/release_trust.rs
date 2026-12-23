//! Release trust-chain matrix: the embedded updater key must accept only a
//! complete, correctly signed and checksummed Windows manifest.

use std::collections::BTreeMap;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use khemnora_desktop_lib::release_trust::{
    allowed_artifact_url, embedded_public_key, parse_checksums, signed_version, verify_artifact,
    verify_manifest,
};
use minisign_verify::PublicKey;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const CONFIG: &str = include_str!("../tauri.conf.json");
const PAYLOAD: &[u8] = include_bytes!("fixtures/update-payload.txt");
const SIGNATURE: &str = include_str!("fixtures/update-payload.txt.sig");
/// The same payload signed for 0.1.0, kept to prove the version binding.
const OLD_SIGNATURE: &str = include_str!("fixtures/update-payload-0.1.0.txt.sig");
/// The version bound into the committed signature fixtures. It is intentionally
/// independent of the current application version: re-signing is a release-key
/// operation, not part of a version bump.
const VERSION: &str = "0.4.18";
const ARTIFACT: &str = "KHEMNORA_0.4.18_x64-setup.exe";

fn config() -> Value {
    serde_json::from_str(CONFIG).expect("tauri.conf.json")
}

fn public_key() -> PublicKey {
    embedded_public_key(&config()).expect("embedded public key")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn manifest(signature: &str, version: &str, url: &str) -> Value {
    json!({
        "version": version,
        "notes": "test release",
        "pub_date": "2026-12-23T00:00:00Z",
        "platforms": {
            "windows-x86_64": { "signature": signature, "url": url }
        }
    })
}

fn url() -> String {
    format!("https://github.com/MHAT-DEV/KHEMNORA/releases/download/v{VERSION}/{ARTIFACT}")
}

/// A temp artifact directory plus a manifest and checksums for it.
fn fixture() -> (TempDir, Value, BTreeMap<String, String>) {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join(ARTIFACT), PAYLOAD).expect("artifact");
    let checksums = BTreeMap::from([(ARTIFACT.to_string(), sha256_hex(PAYLOAD))]);
    (dir, manifest(SIGNATURE.trim(), VERSION, &url()), checksums)
}

fn verify(
    dir: &TempDir,
    manifest: &Value,
    checksums: Option<&BTreeMap<String, String>>,
    require_checksums: bool,
    key: &PublicKey,
) -> Result<(), String> {
    verify_manifest(
        manifest,
        VERSION,
        dir.path(),
        checksums,
        require_checksums,
        key,
    )
    .map(|_| ())
}

#[test]
fn a_complete_signed_manifest_verifies() {
    let (dir, manifest, checksums) = fixture();
    verify(&dir, &manifest, Some(&checksums), true, &public_key()).expect("valid manifest");
}

#[test]
fn a_version_mismatch_is_rejected() {
    let (dir, _, checksums) = fixture();
    let manifest = manifest(SIGNATURE.trim(), "0.4.17", &url());
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("does not match"), "{error}");
}

#[test]
fn a_signature_bound_to_another_version_is_rejected() {
    assert_eq!(signed_version(SIGNATURE.trim()).as_deref(), Some(VERSION));
    assert_eq!(
        signed_version(OLD_SIGNATURE.trim()).as_deref(),
        Some("0.1.0")
    );
    let (dir, _, checksums) = fixture();
    let manifest = manifest(OLD_SIGNATURE.trim(), VERSION, &url());
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("bound to version 0.1.0"), "{error}");
}

#[test]
fn a_missing_signature_is_rejected() {
    let (dir, _, checksums) = fixture();
    let mut manifest = manifest(SIGNATURE.trim(), VERSION, &url());
    manifest["platforms"]["windows-x86_64"]
        .as_object_mut()
        .expect("entry")
        .remove("signature");
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("unsigned"), "{error}");
}

#[test]
fn an_empty_signature_is_rejected() {
    let (dir, _, checksums) = fixture();
    let manifest = manifest("", VERSION, &url());
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("no signature"), "{error}");
}

#[test]
fn an_invalid_signature_is_rejected() {
    let (dir, _, checksums) = fixture();
    let manifest = manifest("AAAA", VERSION, &url());
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("signature"), "{error}");
}

#[test]
fn a_wrong_public_key_is_rejected() {
    let (dir, manifest, checksums) = fixture();
    let other = PublicKey::from_base64("RWS49O0oDnkFd3xlh4AqXWJsHRdrOKjMVh8lhaTeeFVfIXyloIRCs1dw")
        .expect("other key");
    let error = verify(&dir, &manifest, Some(&checksums), true, &other).unwrap_err();
    assert!(error.contains("does not verify"), "{error}");
}

#[test]
fn a_tampered_artifact_is_rejected() {
    let (dir, manifest, _) = fixture();
    let mut tampered = PAYLOAD.to_vec();
    tampered[0] ^= 0xFF;
    std::fs::write(dir.path().join(ARTIFACT), &tampered).expect("tampered artifact");
    // No checksums: only the signature can catch this.
    let error = verify(&dir, &manifest, None, false, &public_key()).unwrap_err();
    assert!(error.contains("does not verify"), "{error}");
}

#[test]
fn a_missing_artifact_is_rejected() {
    let (dir, manifest, checksums) = fixture();
    std::fs::remove_file(dir.path().join(ARTIFACT)).expect("remove artifact");
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("cannot read updater artifact"), "{error}");
}

#[test]
fn a_non_https_url_is_rejected() {
    let (dir, _, checksums) = fixture();
    let manifest = manifest(
        SIGNATURE.trim(),
        VERSION,
        &format!("http://example.test/{ARTIFACT}"),
    );
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("https"), "{error}");
}

#[test]
fn an_https_url_outside_the_release_channel_is_rejected() {
    let (dir, _, checksums) = fixture();
    let manifest = manifest(
        SIGNATURE.trim(),
        VERSION,
        &format!("https://example.test/{ARTIFACT}"),
    );
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("release channel"), "{error}");
    assert!(allowed_artifact_url(&url()));
    assert!(!allowed_artifact_url(&format!(
        "https://example.test/{ARTIFACT}"
    )));
    assert!(!allowed_artifact_url(&format!(
        "http://github.com/MHAT-DEV/KHEMNORA/releases/download/v{VERSION}/{ARTIFACT}"
    )));
}

#[test]
fn a_missing_checksum_is_rejected() {
    let (dir, manifest, _) = fixture();
    let empty = BTreeMap::new();
    let error = verify(&dir, &manifest, Some(&empty), true, &public_key()).unwrap_err();
    assert!(error.contains("no checksum"), "{error}");
}

#[test]
fn a_checksum_mismatch_is_rejected() {
    let (dir, manifest, _) = fixture();
    let wrong = BTreeMap::from([(ARTIFACT.to_string(), "0".repeat(64))]);
    let error = verify(&dir, &manifest, Some(&wrong), true, &public_key()).unwrap_err();
    assert!(error.contains("checksum mismatch"), "{error}");
}

#[test]
fn a_required_checksum_source_cannot_be_omitted() {
    let (dir, manifest, _) = fixture();
    let error = verify(&dir, &manifest, None, true, &public_key()).unwrap_err();
    assert!(error.contains("no checksum source"), "{error}");
}

#[test]
fn a_manifest_without_windows_platforms_is_rejected() {
    let (dir, _, checksums) = fixture();
    let manifest = json!({
        "version": VERSION,
        "platforms": { "linux-x86_64": { "signature": SIGNATURE.trim(), "url": url() } }
    });
    let error = verify(&dir, &manifest, Some(&checksums), true, &public_key()).unwrap_err();
    assert!(error.contains("no Windows artifacts"), "{error}");
}

#[test]
fn the_signature_decoder_rejects_garbage() {
    let key = public_key();
    assert!(verify_artifact(&key, PAYLOAD, "not base64!").is_err());
}

#[test]
fn checksum_files_are_parsed_with_optional_binary_markers() {
    let parsed = parse_checksums(&format!(
        "{hash}  {ARTIFACT}\n{hash} *other.exe\n",
        hash = sha256_hex(PAYLOAD)
    ));
    assert_eq!(parsed.get(ARTIFACT), Some(&sha256_hex(PAYLOAD)));
    assert_eq!(parsed.get("other.exe"), Some(&sha256_hex(PAYLOAD)));
}

#[test]
fn the_signature_is_valid_base64_for_the_documented_format() {
    // Guard the fixture itself: it must decode to a minisign signature text.
    let decoded = STANDARD.decode(SIGNATURE.trim()).expect("fixture base64");
    let text = String::from_utf8(decoded).expect("fixture utf8");
    assert!(text.contains("untrusted comment:"));
}

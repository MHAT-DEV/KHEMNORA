//! End-to-end checks of the `khem-release-trust` release gate.
//!
//! The library matrix lives in `release_trust.rs`; this file runs the actual
//! binary the release workflow invokes, so argument handling and exit codes are
//! covered too.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::json;
use tempfile::TempDir;

const PAYLOAD: &[u8] = include_bytes!("fixtures/update-payload.txt");
const SIGNATURE: &str = include_str!("fixtures/update-payload.txt.sig");
const OLD_SIGNATURE: &str = include_str!("fixtures/update-payload-0.1.0.txt.sig");
const VERSION: &str = "0.4.18";
const ARTIFACT: &str = "KHEMNORA_0.4.18_x64-setup.exe";

fn config() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn url() -> String {
    format!("https://github.com/MHAT-DEV/KHEMNORA/releases/download/v{VERSION}/{ARTIFACT}")
}

struct Fixture {
    dir: TempDir,
    manifest: PathBuf,
    checksums: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join(ARTIFACT), PAYLOAD).expect("artifact");
        let manifest = dir.path().join("latest.json");
        let checksums = dir.path().join("SHA256SUMS.txt");
        std::fs::write(
            &manifest,
            serde_json::to_vec(&json!({
                "version": VERSION,
                "notes": "cli test",
                "pub_date": "2026-12-23T00:00:00Z",
                "platforms": {
                    "windows-x86_64": { "signature": SIGNATURE.trim(), "url": url() }
                }
            }))
            .unwrap(),
        )
        .expect("manifest");
        std::fs::write(&checksums, format!("{}  {ARTIFACT}\n", sha256_hex(PAYLOAD)))
            .expect("checksums");
        Self {
            dir,
            manifest,
            checksums,
        }
    }

    fn artifact_dir(&self) -> &Path {
        self.dir.path()
    }

    fn rewrite_manifest(&self, version: &str, artifact_url: &str) {
        self.rewrite_manifest_signature(version, artifact_url, SIGNATURE.trim());
    }

    fn rewrite_manifest_signature(&self, version: &str, artifact_url: &str, signature: &str) {
        std::fs::write(
            &self.manifest,
            serde_json::to_vec(&json!({
                "version": version,
                "platforms": {
                    "windows-x86_64": { "signature": signature, "url": artifact_url }
                }
            }))
            .unwrap(),
        )
        .expect("manifest");
    }

    fn run(&self, version: &str, with_checksums: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_khem-release-trust"));
        command
            .arg("--manifest")
            .arg(&self.manifest)
            .arg("--version")
            .arg(version)
            .arg("--artifacts")
            .arg(self.artifact_dir())
            .arg("--config")
            .arg(config());
        if with_checksums {
            command.arg("--checksums").arg(&self.checksums);
        }
        command.output().expect("run khem-release-trust")
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn a_signed_manifest_with_checksums_verifies() {
    let fixture = Fixture::new();
    let output = fixture.run(VERSION, true);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("verified windows-x86_64"), "{stdout}");
}

#[test]
fn checksums_cannot_be_omitted() {
    let fixture = Fixture::new();
    let output = fixture.run(VERSION, false);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("--checksums is required"));
}

#[test]
fn a_tampered_artifact_fails_the_gate() {
    let fixture = Fixture::new();
    let mut tampered = PAYLOAD.to_vec();
    tampered[0] ^= 0xFF;
    std::fs::write(fixture.artifact_dir().join(ARTIFACT), tampered).expect("tamper");
    let output = fixture.run(VERSION, true);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("does not verify"));
}

#[test]
fn a_checksum_mismatch_fails_the_gate() {
    let fixture = Fixture::new();
    std::fs::write(
        &fixture.checksums,
        format!("{}  {ARTIFACT}\n", "0".repeat(64)),
    )
    .expect("checksums");
    let output = fixture.run(VERSION, true);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("checksum mismatch"));
}

#[test]
fn a_version_mismatch_fails_the_gate() {
    let fixture = Fixture::new();
    let output = fixture.run("0.4.17", true);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("does not match"));
}

#[test]
fn a_signature_bound_to_another_version_fails_the_gate() {
    let fixture = Fixture::new();
    fixture.rewrite_manifest_signature(VERSION, &url(), OLD_SIGNATURE.trim());
    let output = fixture.run(VERSION, true);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("bound to version 0.1.0"));
}

#[test]
fn an_artifact_outside_the_release_channel_fails_the_gate() {
    let fixture = Fixture::new();
    fixture.rewrite_manifest(VERSION, &format!("https://example.test/{ARTIFACT}"));
    let output = fixture.run(VERSION, true);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("release channel"));
}

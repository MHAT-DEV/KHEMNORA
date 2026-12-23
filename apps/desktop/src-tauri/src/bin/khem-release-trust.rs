//! Verify signed updater artifacts before a release is published.
//!
//! Usage:
//!   khem-release-trust --manifest latest.json --version 0.4.20 \
//!       --artifacts DIR --checksums SHA256SUMS.txt [--config tauri.conf.json]
//!
//! Exit code 0 means every Windows platform entry in the manifest has an
//! existing artifact, a valid signature from the configured public key and a
//! matching checksum. Checksums are required: a release verifier must not be
//! able to pass with only one source of truth.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use khemnora_desktop_lib::release_trust::{embedded_public_key, parse_checksums, verify_manifest};

fn usage() -> ! {
    eprintln!(
        "usage: khem-release-trust --manifest <latest.json> --version <version> \
         --artifacts <dir> --checksums <SHA256SUMS.txt> [--config <tauri.conf.json>]"
    );
    std::process::exit(2)
}

fn run() -> Result<(), String> {
    let mut manifest = None;
    let mut version = None;
    let mut artifacts = None;
    let mut checksums = None;
    let mut config = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--manifest" => manifest = Some(PathBuf::from(value()?)),
            "--version" => version = Some(value()?),
            "--artifacts" => artifacts = Some(PathBuf::from(value()?)),
            "--checksums" => checksums = Some(PathBuf::from(value()?)),
            "--config" => config = Some(PathBuf::from(value()?)),
            "--help" | "-h" => usage(),
            other => return Err(format!("unknown argument {other}")),
        }
    }

    let manifest = manifest.ok_or_else(|| "--manifest is required".to_string())?;
    let version = version.ok_or_else(|| "--version is required".to_string())?;
    let artifacts = artifacts.ok_or_else(|| "--artifacts is required".to_string())?;
    let config =
        config.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json"));

    let config_text = std::fs::read_to_string(&config)
        .map_err(|error| format!("cannot read {}: {error}", config.display()))?;
    let config: serde_json::Value = serde_json::from_str(&config_text)
        .map_err(|error| format!("invalid {}: {error}", config.display()))?;
    let public_key = embedded_public_key(&config)?;

    let manifest_text = std::fs::read_to_string(&manifest)
        .map_err(|error| format!("cannot read {}: {error}", manifest.display()))?;
    let manifest: serde_json::Value = serde_json::from_str(&manifest_text)
        .map_err(|error| format!("invalid {}: {error}", manifest.display()))?;

    let checksum_path = checksums.ok_or_else(|| "--checksums is required".to_string())?;
    let text = std::fs::read_to_string(&checksum_path)
        .map_err(|error| format!("cannot read {}: {error}", checksum_path.display()))?;
    let checksums: BTreeMap<String, String> = parse_checksums(&text);

    let verified = verify_manifest(
        &manifest,
        &version,
        &artifacts,
        Some(&checksums),
        true,
        &public_key,
    )?;
    for artifact in verified {
        println!(
            "verified {} {} sha256={}",
            artifact.platform,
            artifact.path.display(),
            artifact.sha256
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("release trust check failed: {error}");
            ExitCode::FAILURE
        }
    }
}

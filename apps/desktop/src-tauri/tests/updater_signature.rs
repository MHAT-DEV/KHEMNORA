//! Cryptographic chain check for the embedded updater public key.
//!
//! The payload is signed with the KHEMNORA updater private key (which never
//! enters the repository). This test proves that the public key committed in
//! `tauri.conf.json` verifies that signature and rejects tampered bytes.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use minisign_verify::{PublicKey, Signature};
use serde_json::Value;

const CONFIG: &str = include_str!("../tauri.conf.json");
const PAYLOAD: &[u8] = include_bytes!("fixtures/update-payload.txt");
const SIGNATURE_B64: &str = include_str!("fixtures/update-payload.txt.sig");

fn embedded_public_key() -> PublicKey {
    let config: Value = serde_json::from_str(CONFIG).expect("tauri.conf.json");
    let encoded = config["plugins"]["updater"]["pubkey"]
        .as_str()
        .expect("updater pubkey");
    let decoded = STANDARD.decode(encoded.trim()).expect("pubkey base64");
    let decoded = String::from_utf8(decoded).expect("pubkey utf8");
    let key_line = decoded.lines().nth(1).expect("minisign key line").trim();
    PublicKey::from_base64(key_line).expect("minisign public key")
}

fn fixture_signature() -> Signature {
    let decoded = STANDARD
        .decode(SIGNATURE_B64.trim())
        .expect("signature base64");
    let text = String::from_utf8(decoded).expect("signature utf8");
    Signature::decode(&text).expect("minisign signature")
}

#[test]
fn embedded_public_key_verifies_the_signed_payload() {
    embedded_public_key()
        .verify(PAYLOAD, &fixture_signature(), false)
        .expect("embedded public key must verify the fixture signature");
}

#[test]
fn embedded_public_key_rejects_tampered_payloads() {
    let mut tampered = PAYLOAD.to_vec();
    tampered[0] ^= 0xFF;
    assert!(embedded_public_key()
        .verify(&tampered, &fixture_signature(), false)
        .is_err());
}

#[test]
fn embedded_public_key_rejects_another_key() {
    // A syntactically valid key that did not sign the fixture.
    let other = PublicKey::from_base64("RWS49O0oDnkFd3xlh4AqXWJsHRdrOKjMVh8lhaTeeFVfIXyloIRCs1dw")
        .expect("other key");
    assert!(other.verify(PAYLOAD, &fixture_signature(), false).is_err());
}

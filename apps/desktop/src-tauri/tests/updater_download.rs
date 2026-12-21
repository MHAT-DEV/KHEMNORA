//! Real updater download path against a local HTTP release stub.
//!
//! This is not a mock of the updater: it builds a real Tauri updater, fetches a
//! real manifest over HTTP, downloads the payload and runs the real minisign
//! verification. Installation and restart are intentionally not exercised here
//! (the Windows installer exits the process); see docs/UPDATES.md.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tauri_plugin_updater::{Updater, UpdaterExt};

const CONFIG: &str = include_str!("../tauri.conf.json");
const PAYLOAD: &[u8] = include_bytes!("fixtures/update-payload.txt");
const SIGNATURE_B64: &str = include_str!("fixtures/update-payload.txt.sig");

fn embedded_pubkey() -> String {
    let config: Value = serde_json::from_str(CONFIG).expect("tauri.conf.json");
    config["plugins"]["updater"]["pubkey"]
        .as_str()
        .expect("updater pubkey")
        .to_string()
}

struct Stub {
    address: SocketAddr,
    routes: Routes,
}

type Routes = Arc<Mutex<HashMap<String, (u16, String, Vec<u8>)>>>;

impl Stub {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub");
        let address = listener.local_addr().expect("stub address");
        let routes: Routes = Arc::new(Mutex::new(HashMap::new()));
        let shared = Arc::clone(&routes);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, content_type, body) = shared
                    .lock()
                    .unwrap()
                    .get(&path)
                    .cloned()
                    .unwrap_or((404, "text/plain".into(), b"not found".to_vec()));
                let response = format!(
                    "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    if status == 200 { "OK" } else { "Error" },
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        Self { address, routes }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.address, path)
    }

    fn route(&self, path: &str, status: u16, content_type: &str, body: Vec<u8>) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_string(), (status, content_type.to_string(), body));
    }

    fn manifest(&self, payload_path: &str, signature: &str) {
        self.manifest_version(payload_path, signature, "0.1.0");
    }

    fn manifest_version(&self, payload_path: &str, signature: &str, version: &str) {
        let manifest = json!({
            "version": version,
            "notes": "local updater integration test",
            "pub_date": "2026-12-20T00:00:00Z",
            "platforms": {
                "windows-x86_64": {
                    "url": self.url(payload_path),
                    "signature": signature,
                }
            }
        });
        self.route(
            "/latest.json",
            200,
            "application/json",
            serde_json::to_vec(&manifest).unwrap(),
        );
    }
}

fn updater(stub: &Stub) -> (tauri::App<tauri::test::MockRuntime>, Updater) {
    let mut context = tauri::test::mock_context(tauri::test::noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".to_string(),
        json!({ "pubkey": embedded_pubkey() }),
    );
    let app = tauri::test::mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .expect("mock app");
    let updater = app
        .updater_builder()
        .endpoints(vec![stub.url("/latest.json").parse().unwrap()])
        .unwrap()
        .pubkey(embedded_pubkey())
        // The fixture is signed for the current 0.1.0 version; accept it so the
        // download/verification path can be exercised without a newer release.
        .version_comparator(|_, _| true)
        .no_proxy()
        .build()
        .expect("updater");
    (app, updater)
}

#[test]
fn signed_payload_downloads_and_verifies_with_progress() {
    let stub = Stub::start();
    stub.manifest("/payload.bin", SIGNATURE_B64.trim());
    stub.route(
        "/payload.bin",
        200,
        "application/octet-stream",
        PAYLOAD.to_vec(),
    );
    let (_app, updater) = updater(&stub);

    let update = tauri::async_runtime::block_on(updater.check())
        .expect("check")
        .expect("update available");
    assert_eq!(update.version, "0.1.0");
    assert_eq!(
        update.body.as_deref(),
        Some("local updater integration test")
    );

    let mut downloaded = 0usize;
    let mut finished = false;
    let bytes = tauri::async_runtime::block_on(
        update.download(|chunk, _total| downloaded += chunk, || finished = true),
    )
    .expect("download");
    assert_eq!(bytes, PAYLOAD);
    assert_eq!(downloaded, PAYLOAD.len());
    assert!(finished);
}

#[test]
fn tampered_payload_is_rejected() {
    let stub = Stub::start();
    stub.manifest("/payload.bin", SIGNATURE_B64.trim());
    let mut tampered = PAYLOAD.to_vec();
    tampered[0] ^= 0xFF;
    stub.route("/payload.bin", 200, "application/octet-stream", tampered);
    let (_app, updater) = updater(&stub);

    let update = tauri::async_runtime::block_on(updater.check())
        .expect("check")
        .expect("update available");
    let error = tauri::async_runtime::block_on(update.download(|_, _| {}, || {}))
        .expect_err("tampered payload must fail");
    assert!(
        matches!(error, tauri_plugin_updater::Error::Minisign(_)),
        "{error:?}"
    );
}

#[test]
fn wrong_signature_is_rejected() {
    let stub = Stub::start();
    // A syntactically valid signature from a different key.
    stub.manifest(
        "/payload.bin",
        "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTNDlPMG9EbmtGZHlUUVZReFVmT3hOZEM3OGZocEZaVUo5NW1ZUlNGNlFsMTcxbHAyYjJzTHdRYmF1RWl4ejRra0trYndaampLZXI1L05OejE5bFdNdnRKMjNZemxLZWdjPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3NzAyNzU4CWZpbGU6dXBkYXRlLXBheWxvYWQudHh0CXZlcnNpb246MC4xLjAKZ3E1TWl4N2k5eVBDNTJvV3lua0VIYkdXUzRFeGpJMW42VUpucmdOTFQzeXJuVjlmenpPbWl3WXI4R01OdEtnall6Q1JSNFRHOUZzemdoU1NuSzRORHc9PQo=",
    );
    stub.route(
        "/payload.bin",
        200,
        "application/octet-stream",
        PAYLOAD.to_vec(),
    );
    let (_app, updater) = updater(&stub);

    let update = tauri::async_runtime::block_on(updater.check())
        .expect("check")
        .expect("update available");
    let error = tauri::async_runtime::block_on(update.download(|_, _| {}, || {}))
        .expect_err("wrong signature must fail");
    assert!(
        matches!(error, tauri_plugin_updater::Error::Minisign(_)),
        "{error:?}"
    );
}

#[test]
fn failed_payload_download_is_reported() {
    let stub = Stub::start();
    stub.manifest("/payload.bin", SIGNATURE_B64.trim());
    stub.route("/payload.bin", 500, "text/plain", b"boom".to_vec());
    let (_app, updater) = updater(&stub);

    let update = tauri::async_runtime::block_on(updater.check())
        .expect("check")
        .expect("update available");
    let error = tauri::async_runtime::block_on(update.download(|_, _| {}, || {}))
        .expect_err("HTTP failure must be reported");
    assert!(
        matches!(error, tauri_plugin_updater::Error::Network(_)),
        "{error:?}"
    );
}

#[test]
fn truncated_payload_is_rejected() {
    let stub = Stub::start();
    stub.manifest("/payload.bin", SIGNATURE_B64.trim());
    stub.route(
        "/payload.bin",
        200,
        "application/octet-stream",
        PAYLOAD[..PAYLOAD.len() / 2].to_vec(),
    );
    let (_app, updater) = updater(&stub);

    let update = tauri::async_runtime::block_on(updater.check())
        .expect("check")
        .expect("update available");
    let error = tauri::async_runtime::block_on(update.download(|_, _| {}, || {}))
        .expect_err("truncated payload must fail");
    assert!(
        matches!(error, tauri_plugin_updater::Error::Minisign(_)),
        "{error:?}"
    );
}

#[test]
fn manifest_version_must_match_the_signed_version() {
    let stub = Stub::start();
    // The fixture signature is bound to 0.1.0; a manifest claiming 0.2.0 must
    // not be able to reuse it.
    stub.manifest_version("/payload.bin", SIGNATURE_B64.trim(), "0.2.0");
    stub.route(
        "/payload.bin",
        200,
        "application/octet-stream",
        PAYLOAD.to_vec(),
    );
    let (_app, updater) = updater(&stub);

    let update = tauri::async_runtime::block_on(updater.check())
        .expect("check")
        .expect("update available");
    let error = tauri::async_runtime::block_on(update.download(|_, _| {}, || {}))
        .expect_err("version mismatch must fail");
    assert!(
        matches!(
            error,
            tauri_plugin_updater::Error::SignedVersionMismatch { .. }
        ),
        "{error:?}"
    );
}

#[test]
fn manifest_without_the_current_platform_is_rejected() {
    let stub = Stub::start();
    let manifest = json!({
        "version": "0.1.0",
        "platforms": {
            "linux-x86_64": { "url": stub.url("/payload.bin"), "signature": SIGNATURE_B64.trim() }
        }
    });
    stub.route(
        "/latest.json",
        200,
        "application/json",
        serde_json::to_vec(&manifest).unwrap(),
    );
    let (_app, updater) = updater(&stub);
    assert!(tauri::async_runtime::block_on(updater.check()).is_err());
}

#[test]
fn missing_manifest_is_reported() {
    let stub = Stub::start();
    // No /latest.json route: the stub answers 404.
    let (_app, updater) = updater(&stub);
    assert!(tauri::async_runtime::block_on(updater.check()).is_err());
}

#[test]
fn malformed_manifest_is_rejected() {
    let stub = Stub::start();
    stub.route(
        "/latest.json",
        200,
        "application/json",
        b"{not json".to_vec(),
    );
    let (_app, updater) = updater(&stub);
    let error = match tauri::async_runtime::block_on(updater.check()) {
        Ok(_) => panic!("invalid manifest must fail"),
        Err(error) => error,
    };
    assert!(
        format!("{error}").to_lowercase().contains("manifest")
            || format!("{error}").to_lowercase().contains("json"),
        "{error:?}"
    );
}

#[test]
fn missing_update_package_is_reported() {
    let stub = Stub::start();
    // The manifest is valid and signed, but the payload route is absent (404).
    stub.manifest("/missing.bin", SIGNATURE_B64.trim());
    let (_app, updater) = updater(&stub);
    let update = tauri::async_runtime::block_on(updater.check())
        .expect("check")
        .expect("update available");
    let error = tauri::async_runtime::block_on(update.download(|_, _| {}, || {}))
        .expect_err("missing package must fail");
    assert!(
        format!("{error:?}").contains("Network") || format!("{error:?}").contains("404"),
        "{error:?}"
    );
}

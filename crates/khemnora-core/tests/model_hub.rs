//! Model discovery and download against a local Hugging Face-shaped stub.
//! No test depends on Hugging Face availability or on real credentials.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use khemnora_core::config::Config;
use khemnora_core::model_hub::{DownloadControl, DownloadOutcome, HfClient, HF_ENDPOINT_ENV};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

mod common;

/// The endpoint is process-wide, so HTTP tests run one at a time.
fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Route {
    fragment: &'static str,
    status: u16,
    body: Vec<u8>,
}

/// Minimal HTTP stub: matches a path fragment and serves one fixed response.
fn spawn_stub(routes: Vec<Route>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    common::wait_for_listener(address);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                // Readiness probe from wait_for_listener: not a request.
                continue;
            }
            let request = String::from_utf8_lossy(&buffer[..read]);
            let path = request.lines().next().unwrap_or_default();
            let route = routes
                .iter()
                .find(|route| path.contains(route.fragment))
                .expect("stub received an unexpected request");
            let reason = if route.status == 200 { "OK" } else { "Error" };
            let header = format!(
                "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                route.status,
                route.body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&route.body);
        }
    });
    format!("http://{address}")
}

/// Stub that honors `Range: bytes=N-` with a 206 response.
fn spawn_range_stub(body: Vec<u8>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    common::wait_for_listener(address);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                // Readiness probe from wait_for_listener: not a request.
                continue;
            }
            let request = String::from_utf8_lossy(&buffer[..read]);
            let start = request
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Range: bytes=")
                        .and_then(|rest| rest.trim_end_matches('-').parse::<usize>().ok())
                        .or_else(|| {
                            line.strip_prefix("range: bytes=")
                                .and_then(|rest| rest.trim_end_matches('-').parse::<usize>().ok())
                        })
                })
                .unwrap_or(0);
            let (status, header, payload): (String, String, Vec<u8>) = if start > 0 {
                (
                    "206 Partial Content".to_string(),
                    format!(
                        "Content-Range: bytes {start}-{}/{}\r\n",
                        body.len() - 1,
                        body.len()
                    ),
                    body[start..].to_vec(),
                )
            } else {
                ("200 OK".to_string(), String::new(), body.clone())
            };
            let head = format!(
                "HTTP/1.1 {status}\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&payload);
        }
    });
    format!("http://{address}")
}

#[test]
fn hugging_face_client_discovers_and_downloads_through_a_local_endpoint() {
    let _guard = env_lock();
    let model_bytes: &[u8] = b"GGUF controlled model payload for the hub test";
    let digest = hex::encode(Sha256::digest(model_bytes));
    let details = serde_json::json!({
        "id": "acme/embed",
        "author": "acme",
        "pipeline_tag": "feature-extraction",
        "tags": ["gguf", "license:mit"],
        "downloads": 42,
        "siblings": [
            {"rfilename": "model.gguf", "size": model_bytes.len(),
             "lfs": {"size": model_bytes.len(), "sha256": digest}},
            {"rfilename": "other.gguf", "size": model_bytes.len()},
            {"rfilename": "cancel.gguf", "size": model_bytes.len()}
        ]
    });
    let search = serde_json::json!([details]).to_string();
    let endpoint = spawn_stub(vec![
        Route {
            fragment: "/api/models/acme/embed",
            status: 200,
            body: details.to_string().into_bytes(),
        },
        Route {
            fragment: "/api/models?",
            status: 200,
            body: search.into_bytes(),
        },
        Route {
            fragment: "/resolve/main/",
            status: 200,
            body: model_bytes.to_vec(),
        },
    ]);
    std::env::set_var(HF_ENDPOINT_ENV, &endpoint);

    let directory = TempDir::new().unwrap();
    let config = Config::load(Some(directory.path().join("vault"))).unwrap();
    let client = HfClient::anonymous();

    let results = client.search("embedding", 5).expect("search");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].id, "acme/embed");
    assert_eq!(results[0].downloads, 42);
    assert!(!results[0].gated);

    let details = client.details("acme/embed").expect("details");
    assert_eq!(details.primary_gguf().unwrap().name, "model.gguf");

    let cancel = AtomicBool::new(false);
    let pause = AtomicBool::new(false);
    let control = DownloadControl::new(&cancel, &pause);
    let mut updates = Vec::new();
    let outcome = client
        .download(
            &config,
            "acme/embed",
            "model.gguf",
            Some(&digest),
            &control,
            &mut |done, total| updates.push((done, total)),
        )
        .expect("download");
    let DownloadOutcome::Completed(outcome) = outcome else {
        panic!("expected a completed download, got {outcome:?}");
    };
    assert_eq!(std::fs::read(&outcome.path).unwrap(), model_bytes);
    assert_eq!(outcome.sha256, digest);
    assert_eq!(
        outcome.integrity,
        khemnora_core::IntegrityStatus::VerifiedSha256
    );
    assert!(updates
        .iter()
        .any(|(done, _)| *done == model_bytes.len() as u64));

    // An existing model file is never overwritten.
    assert!(client
        .download(
            &config,
            "acme/embed",
            "model.gguf",
            Some(&digest),
            &control,
            &mut |_, _| {}
        )
        .is_err());

    // A wrong checksum fails and leaves no artifact behind.
    let wrong = "0".repeat(64);
    assert!(client
        .download(
            &config,
            "acme/embed",
            "other.gguf",
            Some(&wrong),
            &control,
            &mut |_, _| {}
        )
        .is_err());
    let models = directory.path().join("vault").join("models");
    assert!(!models.join("other.gguf").exists());
    assert!(!models.join("other.gguf.part").exists());

    // Cancellation stops the transfer and removes the partial file.
    let cancelled = AtomicBool::new(true);
    let not_paused = AtomicBool::new(false);
    let outcome = client
        .download(
            &config,
            "acme/embed",
            "cancel.gguf",
            None,
            &DownloadControl::new(&cancelled, &not_paused),
            &mut |_, _| {},
        )
        .expect("cancelled transfer is not an error");
    assert_eq!(outcome, DownloadOutcome::Cancelled);
    assert!(!models.join("cancel.gguf").exists());
    assert!(!models.join("cancel.gguf.part").exists());

    std::env::remove_var(HF_ENDPOINT_ENV);
}

#[test]
fn a_paused_download_resumes_from_the_partial_file() {
    let _guard = env_lock();
    let mut body = b"GGUF".to_vec();
    body.resize(body.len() + 2 * 1024 * 1024, b'x');
    let endpoint = spawn_range_stub(body.clone());
    std::env::set_var(HF_ENDPOINT_ENV, &endpoint);

    let directory = TempDir::new().unwrap();
    let config = Config::load(Some(directory.path().join("vault"))).unwrap();
    let client = HfClient::anonymous();

    let cancel = AtomicBool::new(false);
    let pause = AtomicBool::new(false);
    let outcome = client
        .download(
            &config,
            "acme/embed",
            "resume.gguf",
            None,
            &DownloadControl::new(&cancel, &pause),
            &mut |done, _| {
                if done >= 400_000 {
                    pause.store(true, Ordering::SeqCst);
                }
            },
        )
        .expect("first attempt");
    let DownloadOutcome::Paused { downloaded } = outcome else {
        panic!("expected a pause, got {outcome:?}");
    };
    assert!(downloaded >= 400_000 && downloaded < body.len() as u64);

    // A new process-equivalent call resumes the same partial file.
    let cancel = AtomicBool::new(false);
    let pause = AtomicBool::new(false);
    let outcome = client
        .download(
            &config,
            "acme/embed",
            "resume.gguf",
            None,
            &DownloadControl::new(&cancel, &pause),
            &mut |_, _| {},
        )
        .expect("resume");
    let DownloadOutcome::Completed(outcome) = outcome else {
        panic!("expected completion, got {outcome:?}");
    };
    assert_eq!(outcome.resumed_from, downloaded);
    assert_eq!(std::fs::read(&outcome.path).unwrap(), body);
    assert_eq!(outcome.integrity, khemnora_core::IntegrityStatus::SizeOnly);

    std::env::remove_var(HF_ENDPOINT_ENV);
}

//! Model discovery and download against a local Hugging Face-shaped stub.
//! No test depends on Hugging Face availability or on real credentials.

use std::io::{Read, Write};
use std::sync::atomic::AtomicBool;

use khemnora_core::config::Config;
use khemnora_core::model_hub::{HfClient, HF_ENDPOINT_ENV};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

struct Route {
    fragment: &'static str,
    status: u16,
    body: Vec<u8>,
}

/// Minimal HTTP stub: matches a path fragment and serves one fixed response.
fn spawn_stub(routes: Vec<Route>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap_or(0);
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

#[test]
fn hugging_face_client_discovers_and_downloads_through_a_local_endpoint() {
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
    let mut updates = Vec::new();
    let outcome = client
        .download(
            &config,
            "acme/embed",
            "model.gguf",
            Some(&digest),
            &cancel,
            &mut |done, total| updates.push((done, total)),
        )
        .expect("download");
    assert_eq!(std::fs::read(&outcome.path).unwrap(), model_bytes);
    assert_eq!(outcome.sha256, digest);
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
            &cancel,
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
            &cancel,
            &mut |_, _| {}
        )
        .is_err());
    let models = directory.path().join("vault").join("models");
    assert!(!models.join("other.gguf").exists());
    assert!(!models.join("other.gguf.part").exists());

    // Cancellation stops the transfer and removes the partial file.
    let cancelled = AtomicBool::new(true);
    assert!(client
        .download(
            &config,
            "acme/embed",
            "cancel.gguf",
            None,
            &cancelled,
            &mut |_, _| {}
        )
        .is_err());
    assert!(!models.join("cancel.gguf").exists());
    assert!(!models.join("cancel.gguf.part").exists());

    std::env::remove_var(HF_ENDPOINT_ENV);
}

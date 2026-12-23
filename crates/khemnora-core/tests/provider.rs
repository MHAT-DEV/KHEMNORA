//! Provider adapter tests. No real network: the HTTP stub is a local listener.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use khemnora_core::provider::{
    build_chat_payload, chat_url, parse_chat_response, CompletionRequest, LanguageProvider,
    OpenAICompatibleProvider,
};
use khemnora_core::KhemnoraError;
use serde_json::{json, Value};

mod common;

/// Serve exactly one HTTP request, record it verbatim and answer with `status`
/// and `body`. Returns the base URL (ending in `/v1`) and the recorded request.
fn spawn_stub(status: &str, body: &str) -> (String, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub listener");
    let addr = listener.local_addr().expect("stub address");
    let recorded = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&recorded);
    let status = status.to_string();
    let body = body.to_string();
    common::wait_for_listener(addr);

    thread::spawn(move || loop {
        let (mut stream, _) = listener.accept().expect("accept request");
        let mut data = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let read = stream.read(&mut buffer).expect("read request");
            if read == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..read]);
            if let Some(end) = find_header_end(&data) {
                let head = String::from_utf8_lossy(&data[..end]).to_string();
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if name.trim().eq_ignore_ascii_case("content-length") {
                            value.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                if data.len() >= end + 4 + length {
                    break;
                }
            }
        }
        if data.is_empty() {
            // Readiness probe from wait_for_listener: not a request.
            continue;
        }
        *sink.lock().expect("record request") = String::from_utf8_lossy(&data).to_string();

        let response = format!(
            "{status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
        stream.flush().expect("flush response");
        break;
    });

    (format!("http://{addr}/v1"), recorded)
}

fn find_header_end(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|window| window == b"\r\n\r\n")
}

#[test]
fn chat_url_normalizes_trailing_slash() {
    assert_eq!(
        chat_url("http://localhost:11434/v1/"),
        "http://localhost:11434/v1/chat/completions"
    );
    assert_eq!(
        chat_url("https://api.openai.com/v1"),
        "https://api.openai.com/v1/chat/completions"
    );
}

#[test]
fn payload_includes_system_message_only_when_present() {
    let without = build_chat_payload("m", &CompletionRequest::new("hello"));
    assert_eq!(without["messages"].as_array().map(Vec::len), Some(1));
    assert_eq!(without["messages"][0]["role"], "user");
    assert_eq!(without["messages"][0]["content"], "hello");

    let with = build_chat_payload(
        "m",
        &CompletionRequest::new("hello").with_system("be terse"),
    );
    assert_eq!(with["messages"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        with["messages"][0],
        json!({"role": "system", "content": "be terse"})
    );
    assert_eq!(
        with["messages"][1],
        json!({"role": "user", "content": "hello"})
    );
    assert_eq!(with["model"], "m");
    assert_eq!(with["temperature"], 0.0);
}

#[test]
fn payload_includes_max_tokens_only_when_set() {
    let request = CompletionRequest::new("hello");
    assert!(build_chat_payload("m", &request)
        .get("max_tokens")
        .is_none());

    let request = request.with_max_tokens(64);
    assert_eq!(build_chat_payload("m", &request)["max_tokens"], 64);
}

#[test]
fn parsing_reads_text_and_reported_model() {
    let response = parse_chat_response(
        r#"{"model":"served-model","choices":[{"message":{"role":"assistant","content":"hi"}}]}"#,
        "configured-model",
    )
    .expect("parse response");
    assert_eq!(response.text, "hi");
    assert_eq!(response.model, "served-model");
}

#[test]
fn parsing_falls_back_to_configured_model() {
    let response = parse_chat_response(
        r#"{"choices":[{"message":{"content":"hi"}}]}"#,
        "configured-model",
    )
    .expect("parse response");
    assert_eq!(response.model, "configured-model");
}

#[test]
fn parsing_rejects_malformed_body() {
    let error = parse_chat_response("not json", "m").expect_err("malformed body");
    match error {
        KhemnoraError::Provider(message) => assert!(message.contains("malformed JSON")),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn parsing_rejects_missing_content() {
    let error = parse_chat_response(r#"{"choices":[]}"#, "m").expect_err("missing content");
    match error {
        KhemnoraError::Provider(message) => {
            assert!(message.contains("choices[0].message.content"))
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn complete_posts_chat_request_with_auth_and_parses_response() {
    let (base_url, recorded) = spawn_stub(
        "HTTP/1.1 200 OK",
        r#"{"model":"stub-model","choices":[{"message":{"content":"pong"}}]}"#,
    );
    let provider =
        OpenAICompatibleProvider::new(base_url, "test-model", Some("secret-key".to_string()));
    let request = CompletionRequest::new("ping")
        .with_system("sys")
        .with_max_tokens(32);

    let response = provider.complete(&request).expect("completion");
    assert_eq!(response.text, "pong");
    assert_eq!(response.model, "stub-model");

    let raw = recorded.lock().expect("recorded request").clone();
    let lower = raw.to_lowercase();
    assert!(
        lower.starts_with("post /v1/chat/completions "),
        "unexpected request line: {lower}"
    );
    assert!(lower.contains("authorization: bearer secret-key"));
    assert!(lower.contains("content-type: application/json"));

    let body = raw.split("\r\n\r\n").nth(1).expect("request body");
    let payload: Value = serde_json::from_str(body).expect("JSON body");
    assert_eq!(payload["model"], "test-model");
    assert_eq!(payload["messages"][0]["content"], "sys");
    assert_eq!(payload["messages"][1]["content"], "ping");
    assert_eq!(payload["max_tokens"], 32);
}

#[test]
fn complete_omits_authorization_without_key() {
    let (base_url, recorded) = spawn_stub(
        "HTTP/1.1 200 OK",
        r#"{"choices":[{"message":{"content":"ok"}}]}"#,
    );
    let provider = OpenAICompatibleProvider::new(base_url, "test-model", None);

    provider
        .complete(&CompletionRequest::new("ping"))
        .expect("completion");

    let raw = recorded.lock().expect("recorded request").clone();
    assert!(!raw.to_lowercase().contains("authorization:"));
}

#[test]
fn complete_reports_http_status_and_body_excerpt() {
    let (base_url, _recorded) =
        spawn_stub("HTTP/1.1 500 Internal Server Error", "boom: model exploded");
    let provider = OpenAICompatibleProvider::new(base_url, "test-model", None);

    let error = provider
        .complete(&CompletionRequest::new("ping"))
        .expect_err("HTTP error");
    match error {
        KhemnoraError::Provider(message) => {
            assert!(message.contains("500"), "message: {message}");
            assert!(message.contains("boom"), "message: {message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn local_provider_reports_only_an_explicit_context_window() {
    use khemnora_core::generation::GenerationConfig;
    use khemnora_core::provider::LocalProvider;

    let config = GenerationConfig {
        context_length: 0,
        ..GenerationConfig::default()
    };
    assert_eq!(
        LocalProvider::new("model.gguf", config).context_length(),
        None,
        "automatic context is unknown to callers"
    );
    let config = GenerationConfig {
        context_length: 2_048,
        ..GenerationConfig::default()
    };
    assert_eq!(
        LocalProvider::new("model.gguf", config).context_length(),
        Some(2_048)
    );
}

//! AI service tests. A static provider returns canned text and records calls.

use std::sync::Mutex;

use khemnora_core::ai::{
    analyze_contradictions, consolidate_memories, extract_memories, suggest_relationships,
    summarize_memory,
};
use khemnora_core::{
    CompletionRequest, CompletionResponse, KhemnoraError, LanguageProvider, Memory, MemoryKind,
    Result, VerificationStatus,
};
use serde_json::json;

/// Provider returning fixed text and recording every request it receives.
#[derive(Debug)]
struct StaticProvider {
    text: String,
    model: String,
    requests: Mutex<Vec<CompletionRequest>>,
}

impl StaticProvider {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            model: "static-model".to_string(),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<CompletionRequest> {
        self.requests.lock().expect("requests lock").clone()
    }
}

impl LanguageProvider for StaticProvider {
    fn name(&self) -> &str {
        "static"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.requests
            .lock()
            .expect("requests lock")
            .push(request.clone());
        Ok(CompletionResponse {
            text: self.text.clone(),
            model: self.model.clone(),
        })
    }
}

fn memory(id: &str, content: &str) -> Memory {
    Memory {
        id: id.to_string(),
        kind: MemoryKind::Semantic,
        content: content.to_string(),
        abstraction: None,
        cue_anchors: Vec::new(),
        confidence: 0.5,
        verification: VerificationStatus::Unverified,
        importance: 0.5,
        valid_from: None,
        valid_to: None,
        created_at: "2026-01-01T00:00:00.000Z".to_string(),
        updated_at: "2026-01-01T00:00:00.000Z".to_string(),
        archived_at: None,
        revision: 1,
        tags: Vec::new(),
        metadata: json!({}),
    }
}

fn expect_provider_error<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => panic!("expected a provider error"),
        Err(KhemnoraError::Provider(message)) => message,
        Err(other) => panic!("unexpected error: {other:?}"),
    }
}

// ------------------------------------------------------------ extraction

#[test]
fn extracts_memories_from_valid_json() {
    let provider = StaticProvider::new(
        r#"{"memories":[
            {"kind":"semantic","content":"  Rust owns memory safety  ","confidence":0.9,
             "tags":[" rust ","","lang"],"cue_anchors":[" ownership "]}
        ]}"#,
    );

    let result = extract_memories(&provider, "Rust owns memory safety.").expect("extraction");
    assert_eq!(result.model, "static-model");
    assert_eq!(result.memories.len(), 1);
    let extracted = &result.memories[0];
    assert_eq!(extracted.kind, MemoryKind::Semantic);
    assert_eq!(extracted.content, "Rust owns memory safety");
    assert_eq!(extracted.confidence, 0.9);
    assert_eq!(extracted.tags, vec!["rust", "lang"]);
    assert_eq!(extracted.cue_anchors, vec!["ownership"]);

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].system.is_some());
    assert!(requests[0].prompt.contains("Rust owns memory safety."));
}

#[test]
fn extracts_memories_from_fenced_json_with_prose_and_clamps_confidence() {
    let provider = StaticProvider::new(
        "Sure, here you go:\n```json\n{\"memories\":[{\"kind\":\"project\",\"content\":\" Ship phase 5 \",\"confidence\":1.7,\"tags\":[\" phase5 \",\"phase5\"],\"cue_anchors\":[]}]}\n```\nDone.",
    );

    let result = extract_memories(&provider, "Ship phase 5.").expect("extraction");
    assert_eq!(result.memories.len(), 1);
    assert_eq!(result.memories[0].kind, MemoryKind::Project);
    assert_eq!(result.memories[0].content, "Ship phase 5");
    assert_eq!(result.memories[0].confidence, 1.0);
    assert_eq!(result.memories[0].tags, vec!["phase5"]);
}

#[test]
fn extraction_rejects_invalid_json() {
    let provider = StaticProvider::new("this is not JSON");
    let message = expect_provider_error(extract_memories(&provider, "some text"));
    assert!(message.contains("JSON"), "message: {message}");
}

#[test]
fn extraction_rejects_unknown_memory_kind() {
    let provider = StaticProvider::new(
        r#"{"memories":[{"kind":"dream","content":"something","confidence":0.5,"tags":[],"cue_anchors":[]}]}"#,
    );
    let message = expect_provider_error(extract_memories(&provider, "some text"));
    assert!(
        message.contains("unknown memory kind"),
        "message: {message}"
    );
}

#[test]
fn extraction_rejects_empty_content() {
    let provider = StaticProvider::new(
        r#"{"memories":[{"kind":"semantic","content":"   ","confidence":0.5,"tags":[],"cue_anchors":[]}]}"#,
    );
    let message = expect_provider_error(extract_memories(&provider, "some text"));
    assert!(message.contains("content"), "message: {message}");
}

#[test]
fn extraction_rejects_empty_text_without_calling_provider() {
    let provider = StaticProvider::new(r#"{"memories":[]}"#);
    let error = extract_memories(&provider, "   ").expect_err("empty text");
    assert!(matches!(error, KhemnoraError::Invalid(_)));
    assert!(provider.requests().is_empty());
}

// ----------------------------------------------------------- summarize

#[test]
fn summarize_memory_trims_reply() {
    let provider = StaticProvider::new("  short summary \n");
    let summary = summarize_memory(&provider, &memory("m1", "long content")).expect("summary");
    assert_eq!(summary, "short summary");
    assert_eq!(provider.requests().len(), 1);
}

#[test]
fn summarize_memory_rejects_empty_reply() {
    let provider = StaticProvider::new("   \n");
    let message = expect_provider_error(summarize_memory(&provider, &memory("m1", "content")));
    assert!(message.contains("empty summary"), "message: {message}");
}

#[test]
fn summarize_memory_rejects_empty_content_without_calling_provider() {
    let provider = StaticProvider::new("summary");
    let error = summarize_memory(&provider, &memory("m1", "  ")).expect_err("empty content");
    assert!(matches!(error, KhemnoraError::Invalid(_)));
    assert!(provider.requests().is_empty());
}

// ------------------------------------------------------- relationships

#[test]
fn relationships_filter_unknown_ids_and_normalize_relation() {
    let provider = StaticProvider::new(
        r#"{"relationships":[
            {"from_memory_id":"m1","to_memory_id":"m2","relation":"Supports","confidence":0.7,"rationale":" because "},
            {"from_memory_id":"m1","to_memory_id":"ghost","relation":"related","confidence":0.5,"rationale":"unknown target"},
            {"from_memory_id":"m1","to_memory_id":"m1","relation":"related","confidence":0.5,"rationale":"self link"}
        ]}"#,
    );
    let memories = [memory("m1", "alpha"), memory("m2", "beta")];

    let suggestions = suggest_relationships(&provider, &memories).expect("suggestions");
    assert_eq!(suggestions.len(), 1);
    let suggestion = &suggestions[0];
    assert_eq!(suggestion.from_memory_id, "m1");
    assert_eq!(suggestion.to_memory_id, "m2");
    assert_eq!(suggestion.relation, "supports");
    assert_eq!(suggestion.confidence, 0.7);
    assert_eq!(suggestion.rationale, "because");

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].prompt.contains("m1"));
    assert!(requests[0].prompt.contains("m2"));
}

#[test]
fn relationships_require_memories_without_calling_provider() {
    let provider = StaticProvider::new(r#"{"relationships":[]}"#);
    let error = suggest_relationships(&provider, &[]).expect_err("no memories");
    assert!(matches!(error, KhemnoraError::Invalid(_)));
    assert!(provider.requests().is_empty());
}

#[test]
fn relationships_reject_missing_array() {
    let provider = StaticProvider::new(r#"{"items":[]}"#);
    let message = expect_provider_error(suggest_relationships(
        &provider,
        &[memory("m1", "alpha"), memory("m2", "beta")],
    ));
    assert!(message.contains("relationships"), "message: {message}");
}

// ------------------------------------------------------- contradictions

#[test]
fn contradiction_parses_analysis() {
    let provider = StaticProvider::new(
        r#"{"contradicts":true,"confidence":0.4,"explanation":" A says X, B says not X ","resolution":null}"#,
    );
    let analysis = analyze_contradictions(
        &provider,
        &memory("m1", "The deploy is on Monday."),
        &memory("m2", "The deploy is not on Monday."),
    )
    .expect("analysis");
    assert!(analysis.contradicts);
    assert_eq!(analysis.confidence, 0.4);
    assert_eq!(analysis.explanation, "A says X, B says not X");
    assert_eq!(analysis.resolution, None);
}

#[test]
fn contradiction_requires_contradicts_field() {
    let provider = StaticProvider::new(r#"{"confidence":0.5,"explanation":"maybe"}"#);
    let message = expect_provider_error(analyze_contradictions(
        &provider,
        &memory("m1", "a"),
        &memory("m2", "b"),
    ));
    assert!(message.contains("contradicts"), "message: {message}");
}

#[test]
fn contradiction_requires_explanation() {
    let provider =
        StaticProvider::new(r#"{"contradicts":false,"confidence":0.5,"explanation":"  "}"#);
    let message = expect_provider_error(analyze_contradictions(
        &provider,
        &memory("m1", "a"),
        &memory("m2", "b"),
    ));
    assert!(message.contains("explanation"), "message: {message}");
}

// ------------------------------------------------------- consolidation

#[test]
fn consolidation_accepts_valid_plan() {
    let provider = StaticProvider::new(
        r#"{"keep_memory_id":"m1","merge_memory_ids":["m2","m3"],"rationale":" same topic "}"#,
    );
    let memories = [
        memory("m1", "alpha"),
        memory("m2", "alpha again"),
        memory("m3", "alpha once more"),
    ];
    let plan = consolidate_memories(&provider, &memories).expect("plan");
    assert_eq!(plan.keep_memory_id, "m1");
    assert_eq!(plan.merge_memory_ids, vec!["m2", "m3"]);
    assert_eq!(plan.rationale, "same topic");
}

#[test]
fn consolidation_rejects_unknown_keep_id() {
    let provider = StaticProvider::new(
        r#"{"keep_memory_id":"ghost","merge_memory_ids":["m2"],"rationale":""}"#,
    );
    let message = expect_provider_error(consolidate_memories(
        &provider,
        &[memory("m1", "alpha"), memory("m2", "beta")],
    ));
    assert!(message.contains("keep id"), "message: {message}");
}

#[test]
fn consolidation_rejects_unknown_merge_id() {
    let provider = StaticProvider::new(
        r#"{"keep_memory_id":"m1","merge_memory_ids":["ghost"],"rationale":""}"#,
    );
    let message = expect_provider_error(consolidate_memories(
        &provider,
        &[memory("m1", "alpha"), memory("m2", "beta")],
    ));
    assert!(message.contains("merge id"), "message: {message}");
}

#[test]
fn consolidation_rejects_repeated_merge_id() {
    let provider = StaticProvider::new(
        r#"{"keep_memory_id":"m1","merge_memory_ids":["m2","m2"],"rationale":""}"#,
    );
    let message = expect_provider_error(consolidate_memories(
        &provider,
        &[memory("m1", "alpha"), memory("m2", "beta")],
    ));
    assert!(message.contains("repeated"), "message: {message}");
}

#[test]
fn consolidation_rejects_keep_listed_for_merge() {
    let provider =
        StaticProvider::new(r#"{"keep_memory_id":"m1","merge_memory_ids":["m1"],"rationale":""}"#);
    let message = expect_provider_error(consolidate_memories(
        &provider,
        &[memory("m1", "alpha"), memory("m2", "beta")],
    ));
    assert!(message.contains("kept memory"), "message: {message}");
}

#[test]
fn consolidation_requires_two_memories_without_calling_provider() {
    let provider =
        StaticProvider::new(r#"{"keep_memory_id":"m1","merge_memory_ids":["m2"],"rationale":""}"#);
    let error = consolidate_memories(&provider, &[memory("m1", "alpha")]).expect_err("too few");
    assert!(matches!(error, KhemnoraError::Invalid(_)));
    assert!(provider.requests().is_empty());
}

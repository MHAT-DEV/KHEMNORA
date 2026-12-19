//! Public-API integration tests for hybrid retrieval.
//!
//! The derived index is seeded through a second SQLite connection so these
//! tests do not depend on the indexing implementation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use khemnora_core::embedding::{encode_vector, Embedder, HashingEmbedder};
use khemnora_core::{Memory, MemoryKind, NewMemory, RetrievalQuery, Store};
use rusqlite::params;

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
    store: Store,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    Fixture {
        _dir: dir,
        path,
        store,
    }
}

/// Insert the FTS and embedding rows the indexing pass would normally write.
fn seed(path: &Path, memory: &Memory, embedder: &dyn Embedder) {
    let conn = rusqlite::Connection::open(path).expect("seed connection");
    conn.busy_timeout(Duration::from_secs(5))
        .expect("busy timeout");
    conn.execute(
        "INSERT INTO memory_fts (memory_id, content, abstraction, tags) \
         VALUES (?1, ?2, ?3, ?4)",
        params![
            memory.id,
            memory.content,
            memory.abstraction,
            memory.tags.join(" ")
        ],
    )
    .expect("seed fts");
    let vector = embedder.embed(&memory.content);
    conn.execute(
        "INSERT OR REPLACE INTO memory_embeddings \
         (memory_id, model, dim, vector, content_hash, updated_at) \
         VALUES (?1, ?2, ?3, ?4, 'test', ?5)",
        params![
            memory.id,
            embedder.model_id(),
            vector.len() as i64,
            encode_vector(&vector),
            khemnora_core::now_rfc3339()
        ],
    )
    .expect("seed embedding");
}

fn semantic(store: &mut Store, content: &str) -> Memory {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
}

#[test]
fn metadata_filters_and_archived_visibility() {
    let mut fixture = fixture();
    let mut tagged = NewMemory::new(MemoryKind::Project, "Filtered project memory");
    tagged.tags = vec!["travel".into()];
    let tagged = fixture
        .store
        .create_memory(&tagged, "test")
        .expect("create");
    semantic(&mut fixture.store, "Other memory");

    let query = RetrievalQuery {
        tag: Some("travel".into()),
        ..RetrievalQuery::default()
    };
    let result = fixture
        .store
        .hybrid_search(&query, &HashingEmbedder::default())
        .expect("search");
    assert_eq!(result.candidate_count, 1);
    assert_eq!(result.hits[0].memory.id, tagged.id);

    fixture
        .store
        .archive_memory(&tagged.id, "test")
        .expect("archive");
    let excluded = fixture
        .store
        .hybrid_search(&query, &HashingEmbedder::default())
        .expect("search");
    assert!(excluded.hits.is_empty());

    let included = fixture
        .store
        .hybrid_search(
            &RetrievalQuery {
                include_archived: true,
                ..query
            },
            &HashingEmbedder::default(),
        )
        .expect("search");
    assert_eq!(included.hits.len(), 1);
    assert_eq!(included.hits[0].memory.id, tagged.id);
}

#[test]
fn source_expansion_attaches_evidence() {
    let mut fixture = fixture();
    let memory = semantic(&mut fixture.store, "Sourced memory");
    fixture
        .store
        .attach_source(&memory.id, None, Some("line 7"), Some("quote"), "test")
        .expect("attach source");

    let result = fixture
        .store
        .hybrid_search(
            &RetrievalQuery {
                include_sources: true,
                ..RetrievalQuery::default()
            },
            &HashingEmbedder::default(),
        )
        .expect("search");
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].sources.len(), 1);
    assert_eq!(result.hits[0].sources[0].locator.as_deref(), Some("line 7"));
}

#[test]
fn seeded_text_query_returns_relevant_memory() {
    let mut fixture = fixture();
    let embedder = HashingEmbedder::default();
    let bangkok = semantic(&mut fixture.store, "Bangkok is the capital of Thailand");
    let rust = semantic(&mut fixture.store, "Rust is a systems programming language");
    for memory in [&bangkok, &rust] {
        seed(&fixture.path, memory, &embedder);
    }

    let result = fixture
        .store
        .hybrid_search(&RetrievalQuery::for_text("Bangkok Thailand"), &embedder)
        .expect("search");
    assert!(!result.hits.is_empty());
    assert_eq!(result.hits[0].memory.id, bangkok.id);
    assert!(result.hits[0].channels.iter().any(|c| c == "fts"));
    assert!(result.hits[0].channels.iter().any(|c| c == "vector"));
}

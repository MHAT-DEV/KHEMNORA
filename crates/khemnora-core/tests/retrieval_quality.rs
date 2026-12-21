//! Retrieval quality harness over a small, labelled KHEMNORA-style corpus.
//!
//! It is ignored by default because the interesting rows need a real GGUF
//! embedding model. Run it with a model:
//!
//! ```text
//! $env:KHEMNORA_TEST_MODEL = "C:\models\nomic-embed-text-v1.5.Q4_K_M.gguf"
//! cargo test -p khemnora-core --test retrieval_quality -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Every number printed here is computed from the run; nothing is
//! extrapolated. The corpus is deliberately tiny (20 memories, 12 queries) so
//! the harness stays reproducible on an ordinary laptop.

use std::collections::HashSet;
use std::time::Instant;

use khemnora_core::embedding::{Embedder, HashingEmbedder};
use khemnora_core::{MemoryKind, NewMemory, RetrievalQuery, SearchMode, Store, VerificationStatus};

struct Document {
    content: &'static str,
    tag: &'static str,
}

struct Case {
    query: &'static str,
    relevant: &'static [usize],
}

const DOCUMENTS: &[Document] = &[
    Document {
        content: "Bangkok is the capital of Thailand",
        tag: "geo",
    },
    Document {
        content: "The capital of France is Paris",
        tag: "geo",
    },
    Document {
        content: "Rust prevents data races through ownership",
        tag: "code",
    },
    Document {
        content: "SQLite stores the KHEMNORA vault in one database file",
        tag: "storage",
    },
    Document {
        content: "Neural embeddings map text to dense vectors",
        tag: "ml",
    },
    Document {
        content: "Hybrid search fuses lexical and semantic ranks",
        tag: "ml",
    },
    Document {
        content: "The cat sleeps on the windowsill",
        tag: "pets",
    },
    Document {
        content: "Back up the vault before upgrading the application",
        tag: "ops",
    },
    Document {
        content: "กรุงเทพเป็นเมืองหลวงของประเทศไทย",
        tag: "geo-th",
    },
    Document {
        content: "ภาษารัสต์ป้องกัน data race ด้วย ownership",
        tag: "code-th",
    },
    Document {
        content: "ฐานข้อมูล SQLite เก็บข้อมูลแบบ local",
        tag: "storage-th",
    },
    Document {
        content: "การค้นหาแบบ semantic ใช้ vector embeddings",
        tag: "ml-th",
    },
    Document {
        content: "แมวนอนหลับริมหน้าต่าง",
        tag: "pets-th",
    },
    Document {
        content: "KHEMNORA runs fully offline without cloud APIs",
        tag: "product",
    },
    Document {
        content: "Credential Manager protects the vault key on Windows",
        tag: "security",
    },
    Document {
        content: "Indexing is incremental and content-hash based",
        tag: "storage",
    },
    Document {
        content: "The installer upgrades the application without touching the vault",
        tag: "ops",
    },
    Document {
        content: "Thai text has no spaces so bigram indexing bridges substrings",
        tag: "thai",
    },
    Document {
        content: "Reciprocal rank fusion combines ranked lists",
        tag: "ml",
    },
    Document {
        content: "Local inference runs on the CPU and can use a GPU",
        tag: "ml",
    },
];

const CASES: &[Case] = &[
    Case {
        query: "Which city is the capital of Thailand?",
        relevant: &[0, 8],
    },
    Case {
        query: "Where is Paris the capital?",
        relevant: &[1],
    },
    Case {
        query: "Why does Rust not need a garbage collector?",
        relevant: &[2, 9],
    },
    Case {
        query: "How is the vault stored on disk?",
        relevant: &[3, 10, 15],
    },
    Case {
        query: "How do neural vector embeddings work?",
        relevant: &[4, 11, 18],
    },
    Case {
        query: "What combines keyword and semantic search?",
        relevant: &[5, 18],
    },
    Case {
        query: "Where does the cat sleep?",
        relevant: &[6, 12],
    },
    Case {
        query: "What should I do before upgrading?",
        relevant: &[7, 16],
    },
    Case {
        query: "เมืองหลวงของประเทศไทยคืออะไร",
        relevant: &[8, 0],
    },
    Case {
        query: "การค้นหาความหมายด้วย vector",
        relevant: &[11, 4],
    },
    Case {
        query: "Does KHEMNORA need cloud APIs?",
        relevant: &[13],
    },
    Case {
        query: "Where is the vault key kept on Windows?",
        relevant: &[14],
    },
];

#[derive(Default)]
struct Metrics {
    recall5: f64,
    recall10: f64,
    mrr: f64,
    latency_ms: f64,
}

fn recall_at(ranking: &[String], relevant: &HashSet<String>, k: usize) -> f64 {
    if relevant.is_empty() {
        return 0.0;
    }
    let found = ranking
        .iter()
        .take(k)
        .filter(|id| relevant.contains(*id))
        .count();
    found as f64 / relevant.len() as f64
}

fn reciprocal_rank(ranking: &[String], relevant: &HashSet<String>) -> f64 {
    ranking
        .iter()
        .position(|id| relevant.contains(id))
        .map(|index| 1.0 / (index as f64 + 1.0))
        .unwrap_or(0.0)
}

fn run_strategy(
    store: &Store,
    embedder: &dyn Embedder,
    mode: SearchMode,
    min_similarity: Option<f64>,
) -> Metrics {
    let mut metrics = Metrics::default();
    let mut elapsed = 0.0;
    for case in CASES {
        let relevant: HashSet<String> = case
            .relevant
            .iter()
            .filter_map(|index| store_memory_id(store, *index))
            .collect();
        let started = Instant::now();
        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    mode,
                    min_similarity,
                    limit: 10,
                    candidate_pool: 200,
                    ..RetrievalQuery::for_text(case.query)
                },
                embedder,
            )
            .expect("search");
        elapsed += started.elapsed().as_secs_f64() * 1000.0;
        let ranking: Vec<String> = result
            .hits
            .iter()
            .map(|hit| hit.memory.id.clone())
            .collect();
        metrics.recall5 += recall_at(&ranking, &relevant, 5);
        metrics.recall10 += recall_at(&ranking, &relevant, 10);
        metrics.mrr += reciprocal_rank(&ranking, &relevant);
    }
    let count = CASES.len() as f64;
    metrics.recall5 /= count;
    metrics.recall10 /= count;
    metrics.mrr /= count;
    metrics.latency_ms = elapsed / count;
    metrics
}

/// The store assigns ids, so remember the seeded order.
fn store_memory_id(store: &Store, index: usize) -> Option<String> {
    let memories = store
        .list_memories(&khemnora_core::MemoryFilter {
            limit: DOCUMENTS.len(),
            include_archived: true,
            ..Default::default()
        })
        .ok()?;
    // list_memories is newest first; map the corpus index to its row.
    let content = DOCUMENTS.get(index)?.content;
    memories
        .into_iter()
        .find(|memory| memory.content == content)
        .map(|memory| memory.id)
}

fn seed(store: &mut Store) {
    for (index, document) in DOCUMENTS.iter().enumerate() {
        let mut memory = NewMemory::new(MemoryKind::Semantic, document.content);
        memory.tags = vec![document.tag.to_string()];
        memory.verification = VerificationStatus::UserProvided;
        memory.importance = 1.0 - index as f64 / 100.0;
        store.create_memory(&memory, "benchmark").expect("seed");
    }
}

fn print_table(rows: &[(String, Metrics)]) {
    println!("\n| strategy | Recall@5 | Recall@10 | MRR | mean query ms |");
    println!("| --- | --- | --- | --- | --- |");
    for (name, metrics) in rows {
        println!(
            "| {name} | {:.3} | {:.3} | {:.3} | {:.2} |",
            metrics.recall5, metrics.recall10, metrics.mrr, metrics.latency_ms
        );
    }
}

#[test]
#[ignore = "benchmark; set KHEMNORA_TEST_MODEL for the neural rows"]
fn retrieval_quality_report() {
    let mut store = Store::open_in_memory().expect("store");
    store.migrate().expect("migrate");
    seed(&mut store);

    let hashing = HashingEmbedder::default();
    let index_started = Instant::now();
    store.reindex(&hashing).expect("hashing index");
    let hashing_index_ms = index_started.elapsed().as_secs_f64() * 1000.0;

    let mut rows: Vec<(String, Metrics)> = Vec::new();
    rows.push((
        "lexical only (FTS5)".to_string(),
        run_strategy(&store, &hashing, SearchMode::Lexical, None),
    ));
    rows.push((
        "hashing semantic".to_string(),
        run_strategy(&store, &hashing, SearchMode::Semantic, None),
    ));
    rows.push((
        "hashing hybrid (0.2.1 default)".to_string(),
        run_strategy(&store, &hashing, SearchMode::Hybrid, None),
    ));

    println!(
        "\nhashing: {} docs indexed in {hashing_index_ms:.1} ms",
        DOCUMENTS.len()
    );
    println!(
        "corpus: {} memories, {} queries",
        DOCUMENTS.len(),
        CASES.len()
    );

    #[cfg(not(feature = "neural"))]
    println!("\nneural rows skipped: this build has no neural feature");
    #[cfg(feature = "neural")]
    if let Ok(model) = std::env::var("KHEMNORA_TEST_MODEL") {
        let path = std::path::PathBuf::from(&model);
        if path.is_file() {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let spec = khemnora_core::embedding_model::known_model(&stem);
            let neural = khemnora_core::NeuralEmbedder::load(
                &path,
                &khemnora_core::NeuralConfig::default(),
                spec.map(|spec| spec.query_prefix).unwrap_or(""),
                spec.map(|spec| spec.document_prefix).unwrap_or(""),
            )
            .expect("load model");
            let model_bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            let index_started = Instant::now();
            let report = store.reindex(&neural).expect("neural index");
            let neural_index_ms = index_started.elapsed().as_secs_f64() * 1000.0;
            let per_document_ms = if report.embeddings_updated > 0 {
                neural_index_ms / report.embeddings_updated as f64
            } else {
                0.0
            };
            println!(
                "neural model: {stem} ({} MiB), {} embeddings in {neural_index_ms:.1} ms \
                 ({per_document_ms:.1} ms per document)",
                model_bytes / (1024 * 1024),
                report.embeddings_updated
            );
            rows.push((
                "neural semantic".to_string(),
                run_strategy(&store, &neural, SearchMode::Semantic, None),
            ));
            rows.push((
                "neural hybrid".to_string(),
                run_strategy(&store, &neural, SearchMode::Hybrid, None),
            ));
            rows.push((
                "neural hybrid + 0.4 floor".to_string(),
                run_strategy(&store, &neural, SearchMode::Hybrid, Some(0.4)),
            ));
        } else {
            println!("\nneural rows skipped: model file not found");
        }
    }

    print_table(&rows);

    // Sanity only: the harness must produce a usable ranking. Quality claims
    // live in the documentation and are read from the table above.
    for (name, metrics) in &rows {
        assert!(
            metrics.recall10 > 0.0,
            "{name} retrieved nothing relevant at all"
        );
    }
}

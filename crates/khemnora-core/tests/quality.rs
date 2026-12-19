//! Phase 7 quality measurements: retrieval precision and recall, source
//! grounding, memory update correctness, graph consistency and token
//! reduction. Deterministic, in-memory, public API only.

use std::collections::{HashMap, HashSet};

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    ContextRequest, HeuristicTokenizer, MemoryFilter, MemoryKind, MemoryPatch, NewDocument,
    NewEntity, NewMemory, NewRelationship, RetrievalQuery, Store, Tokenizer,
};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

/// Ids created by [`seed_vault`], addressable by stable key.
#[derive(Default)]
struct Vault {
    memories: HashMap<&'static str, String>,
    documents: HashMap<&'static str, String>,
    entities: HashMap<&'static str, String>,
}

impl Vault {
    fn memory(&self, key: &str) -> String {
        self.memories
            .get(key)
            .unwrap_or_else(|| panic!("missing memory `{key}`"))
            .clone()
    }

    fn document(&self, key: &str) -> String {
        self.documents
            .get(key)
            .unwrap_or_else(|| panic!("missing document `{key}`"))
            .clone()
    }

    fn entity(&self, key: &str) -> String {
        self.entities
            .get(key)
            .unwrap_or_else(|| panic!("missing entity `{key}`"))
            .clone()
    }
}

/// Seed a small but varied vault: 30 memories across Rust, Bangkok/Thailand,
/// SQLite and project topics, mixed English and Thai, tagged, with documents,
/// source links, entities and relationships.
fn seed_vault(store: &mut Store) -> Vault {
    let specs: &[(&str, MemoryKind, &str, &[&str])] = &[
        (
            "rust_ownership",
            MemoryKind::Semantic,
            "Rust ownership gives every value exactly one owner. Borrowing lets code read or \
             mutate a value without copying it, and the borrow checker enforces the rules at \
             compile time.",
            &["rust", "memory"],
        ),
        (
            "rust_borrow",
            MemoryKind::Semantic,
            "The Rust borrow checker rejects data races and dangling references before the \
             program runs. Lifetimes describe how long a borrow stays valid.",
            &["rust", "safety"],
        ),
        (
            "rust_async",
            MemoryKind::Procedural,
            "Rust async code needs an executor. Tokio schedules futures and drives them to \
             completion on a thread pool.",
            &["rust", "async"],
        ),
        (
            "rust_error",
            MemoryKind::Procedural,
            "Rust error handling returns Result values. The question-mark operator propagates \
             an error to the caller instead of panicking.",
            &["rust"],
        ),
        (
            "rust_cargo",
            MemoryKind::Semantic,
            "Cargo builds Rust crates and pins dependency versions in Cargo.lock. Workspace \
             members share one lock file and one target directory.",
            &["rust", "build"],
        ),
        (
            "bkk_capital",
            MemoryKind::Semantic,
            "Bangkok is the capital of Thailand and its largest city, with more than ten \
             million residents in the metropolitan area.",
            &["travel", "thailand"],
        ),
        (
            "bkk_thai",
            MemoryKind::Semantic,
            "กรุงเทพเป็นเมืองหลวงของประเทศไทย และเป็นเมืองใหญ่ที่สุดของประเทศ \
             มีแม่น้ำเจ้าพระยาไหลผ่านกลางเมือง",
            &["travel", "thailand"],
        ),
        (
            "bkk_food",
            MemoryKind::Episodic,
            "Bangkok street food stalls serve pad thai, mango sticky rice and spicy noodle \
             soup. Vendors often set up on the sidewalk after sunset.",
            &["travel", "food"],
        ),
        (
            "thai_language",
            MemoryKind::Semantic,
            "ภาษาไทยเขียนโดยไม่มีช่องว่างระหว่างคำ ผู้อ่านต้องแบ่งคำเองจากบริบท \
             และภาษาไทยมีวรรณยุกต์ห้าเสียง",
            &["thai", "language"],
        ),
        (
            "chiangmai",
            MemoryKind::Semantic,
            "Chiang Mai sits in northern Thailand and is cooler and quieter than Bangkok. \
             Old temples and mountain views draw many visitors.",
            &["travel", "thailand"],
        ),
        (
            "thailand_islands",
            MemoryKind::Semantic,
            "Thailand has islands such as Phuket and Koh Samui with diving and beaches. \
             Ferries connect most of them to the mainland.",
            &["travel", "thailand"],
        ),
        (
            "sqlite_wal",
            MemoryKind::Procedural,
            "SQLite write-ahead logging lets many readers run while one writer commits. \
             WAL mode reduces fsync pressure on the main database file.",
            &["sqlite", "storage"],
        ),
        (
            "sqlite_fts",
            MemoryKind::Procedural,
            "SQLite FTS5 provides full-text search and ranks matches with BM25. Tokenizers \
             decide how documents and queries are split into terms.",
            &["sqlite", "search"],
        ),
        (
            "sqlite_txn",
            MemoryKind::Semantic,
            "SQLite transactions are atomic and durable when synchronous mode is configured \
             correctly. A rollback journal or WAL frame restores the old state.",
            &["sqlite"],
        ),
        (
            "sqlite_json",
            MemoryKind::Procedural,
            "SQLite JSON functions query documents stored in ordinary text columns. \
             json_extract and json_each cover most read paths.",
            &["sqlite", "json"],
        ),
        (
            "sqlite_backup",
            MemoryKind::Procedural,
            "SQLite VACUUM INTO writes a consistent backup copy of a live database. \
             The destination must not already exist.",
            &["sqlite", "backup"],
        ),
        (
            "proj_phase7",
            MemoryKind::Project,
            "KHEMNORA Phase 7 evaluates retrieval quality, latency and large-dataset \
             behavior. The harness measures precision, recall, grounding and token savings.",
            &["project", "khemnora"],
        ),
        (
            "proj_tauri",
            MemoryKind::Project,
            "The KHEMNORA desktop app uses Tauri with a Rust backend and a web frontend. \
             The backend exposes the core store over commands.",
            &["project", "khemnora", "desktop"],
        ),
        (
            "proj_mcp",
            MemoryKind::Project,
            "The KHEMNORA MCP server exposes memory tools to other agents over stdio. \
             Tools cover search, remember and context assembly.",
            &["project", "khemnora", "mcp"],
        ),
        (
            "proj_handoff",
            MemoryKind::Project,
            "Handoff packages summarize the working context so the next agent session starts \
             warm. Evidence and open questions travel with the summary.",
            &["project", "khemnora"],
        ),
        (
            "proj_release",
            MemoryKind::Strategic,
            "The release checklist requires passing tests and a verified backup before \
             tagging a version. Rollback notes ship with every release.",
            &["project", "release"],
        ),
        (
            "misc_coffee",
            MemoryKind::Episodic,
            "Espresso needs finely ground coffee and steady high pressure from the machine. \
             A double shot usually runs for about thirty seconds.",
            &["coffee"],
        ),
        (
            "misc_garden",
            MemoryKind::Procedural,
            "Tomatoes in the garden need full sun, deep watering and support stakes. \
             Pruning lower leaves improves airflow.",
            &["garden"],
        ),
        (
            "misc_health",
            MemoryKind::Semantic,
            "Sleep and daily walking both improve memory consolidation. Consistent rest \
             matters more than a single long night.",
            &["health"],
        ),
        (
            "misc_thai_greeting",
            MemoryKind::Working,
            "สวัสดีครับ ยินดีต้อนรับสู่ KHEMNORA ระบบความจำและคลังความรู้ส่วนตัว",
            &["thai"],
        ),
        (
            "misc_weather",
            MemoryKind::Episodic,
            "Bangkok's rainy season usually runs from May to October. Afternoon storms \
             arrive quickly and cool the city.",
            &["weather", "thailand"],
        ),
        (
            "misc_math",
            MemoryKind::Semantic,
            "A prime number has exactly two positive divisors: one and itself. Two is the \
             only even prime.",
            &["math"],
        ),
        (
            "misc_music",
            MemoryKind::Semantic,
            "Thai classical music uses the ranat and the khong wong ensemble. The rhythm is \
             often carried by the ching cymbals.",
            &["music", "thailand"],
        ),
        (
            "misc_db_design",
            MemoryKind::Procedural,
            "Normalize relational schemas first, then denormalize deliberately for read \
             speed. Measure the query plan before adding indexes.",
            &["database"],
        ),
        (
            "misc_agent",
            MemoryKind::Strategic,
            "An agent should cite its sources when it makes claims about stored knowledge. \
             Grounding beats confident guessing.",
            &["project", "agent"],
        ),
    ];

    let mut vault = Vault::default();
    for (index, (key, kind, content, tags)) in specs.iter().enumerate() {
        let mut new = NewMemory::new(*kind, *content);
        new.tags = tags.iter().map(|tag| tag.to_string()).collect();
        new.importance = (index % 5) as f64 / 4.0;
        new.confidence = 0.8;
        let memory = store.create_memory(&new, "quality").expect("seed memory");
        vault.memories.insert(key, memory.id);
    }
    assert_eq!(vault.memories.len(), 30);

    let rust_notes = store
        .add_document(
            &NewDocument::new(
                "rust-ownership-notes.txt",
                "Ownership, borrowing and lifetimes keep Rust memory safe without a collector.",
            ),
            "quality",
        )
        .expect("rust document");
    vault.documents.insert("rust_notes", rust_notes.id.clone());

    let bangkok_notes = store
        .add_document(
            &NewDocument::new(
                "bangkok-notes.txt",
                "บันทึกการเดินทางในกรุงเทพ: อาหาร วัด และรถไฟฟ้า",
            ),
            "quality",
        )
        .expect("bangkok document");
    vault
        .documents
        .insert("bangkok_notes", bangkok_notes.id.clone());

    let rust_ownership = vault.memory("rust_ownership");
    store
        .attach_source(
            &rust_ownership,
            Some(&rust_notes.id),
            Some("section 2"),
            Some("Borrowing lets code read or mutate a value without copying it."),
            "quality",
        )
        .expect("rust source");
    let bkk_thai = vault.memory("bkk_thai");
    store
        .attach_source(
            &bkk_thai,
            Some(&bangkok_notes.id),
            Some("หน้า 3"),
            Some("กรุงเทพเป็นเมืองหลวงของประเทศไทย"),
            "quality",
        )
        .expect("bangkok source");

    let rust = store
        .create_entity(&NewEntity::new("Rust", "language"), "quality")
        .expect("rust entity");
    vault.entities.insert("rust", rust.id.clone());

    let mut bangkok = NewEntity::new("Bangkok", "place");
    bangkok.aliases = vec!["Krung Thep".to_string()];
    let bangkok = store
        .create_entity(&bangkok, "quality")
        .expect("bangkok entity");
    vault.entities.insert("bangkok", bangkok.id.clone());

    let mut thailand = NewEntity::new("Thailand", "place");
    thailand.aliases = vec!["Siam".to_string()];
    let thailand = store
        .create_entity(&thailand, "quality")
        .expect("thailand entity");
    vault.entities.insert("thailand", thailand.id.clone());

    let sqlite = store
        .create_entity(&NewEntity::new("SQLite", "database"), "quality")
        .expect("sqlite entity");
    vault.entities.insert("sqlite", sqlite.id.clone());

    let khemnora = store
        .create_entity(&NewEntity::new("KHEMNORA", "project"), "quality")
        .expect("khemnora entity");
    vault.entities.insert("khemnora", khemnora.id.clone());

    store
        .create_relationship(
            &NewRelationship::new(&bangkok.id, "part_of", &thailand.id),
            "quality",
        )
        .expect("bangkok relationship");
    store
        .create_relationship(
            &NewRelationship::new(&rust.id, "used_by", &khemnora.id),
            "quality",
        )
        .expect("rust relationship");
    store
        .create_relationship(
            &NewRelationship::new(&sqlite.id, "used_by", &khemnora.id),
            "quality",
        )
        .expect("sqlite relationship");

    let links: &[(&str, &str)] = &[
        ("rust_ownership", "rust"),
        ("rust_borrow", "rust"),
        ("bkk_capital", "bangkok"),
        ("bkk_thai", "bangkok"),
        ("sqlite_wal", "sqlite"),
        ("proj_tauri", "khemnora"),
    ];
    for (memory_key, entity_key) in links {
        store
            .link_memory_entity(
                &vault.memory(memory_key),
                &vault.entity(entity_key),
                "subject",
                "quality",
            )
            .expect("link memory entity");
    }

    vault
}

#[test]
fn retrieval_precision_and_recall() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let vault = seed_vault(&mut store);
    store.reindex(&embedder).expect("reindex");

    // Relevant ids are known ground truth for each query.
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "rust",
            "Rust ownership borrow checker memory safety",
            &["rust_ownership", "rust_borrow"],
        ),
        (
            "bangkok",
            "Bangkok capital Thailand largest city",
            &["bkk_capital"],
        ),
        ("thai", "ภาษาไทยเขียนช่องว่างระหว่างคำ", &["thai_language"]),
        (
            "sqlite",
            "SQLite FTS5 full-text search BM25 ranking",
            &["sqlite_fts"],
        ),
        (
            "project",
            "KHEMNORA Tauri desktop application backend",
            &["proj_tauri"],
        ),
        ("food", "sticky rice street food pad thai", &["bkk_food"]),
        (
            "handoff",
            "handoff context agent session",
            &["proj_handoff"],
        ),
    ];

    const K: usize = 5;
    for (name, text, relevant_keys) in cases {
        let relevant: HashSet<String> = relevant_keys.iter().map(|key| vault.memory(key)).collect();
        let result = store
            .hybrid_search(&RetrievalQuery::for_text(*text).with_limit(K), &embedder)
            .expect("search");
        let returned: HashSet<String> = result
            .hits
            .iter()
            .map(|hit| hit.memory.id.clone())
            .collect();
        let found = relevant.intersection(&returned).count();
        let recall = found as f64 / relevant.len() as f64;
        let precision = found as f64 / K as f64;
        println!(
            "retrieval[{name}] k={K} recall={recall:.2} precision={precision:.2} \
             returned={}",
            result.hits.len()
        );

        assert_eq!(recall, 1.0, "query `{text}` missed relevant memories");
        assert!(
            precision >= 0.2,
            "query `{text}` precision {precision:.2} is below 0.2"
        );

        // Scores are normalized into 0..=1 and ordered descending.
        let mut previous = f64::MAX;
        for hit in &result.hits {
            assert!((0.0..=1.0).contains(&hit.score));
            assert!(hit.score <= previous);
            previous = hit.score;
        }
    }

    // The seeded document source travels with retrieval results on request.
    let rust_notes = vault.document("rust_notes");
    let sourced = store
        .hybrid_search(
            &RetrievalQuery {
                include_sources: true,
                ..RetrievalQuery::for_text("Rust ownership borrow")
            },
            &embedder,
        )
        .expect("sourced search");
    assert!(sourced
        .hits
        .iter()
        .flat_map(|hit| hit.sources.iter())
        .any(|source| source.document_id.as_deref() == Some(rust_notes.as_str())));
}

#[test]
fn source_grounding_survives_search_and_context() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();

    let document = store
        .add_document(
            &NewDocument::new(
                "deployment-notes.txt",
                "Deployment runs from the Quokkaline pipeline. The pipeline lives in appendix B.",
            ),
            "quality",
        )
        .expect("document");
    let memory = store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Project,
                "Deployment runs from the Quokkaline pipeline.",
            ),
            "quality",
        )
        .expect("memory");
    store
        .attach_source(
            &memory.id,
            Some(&document.id),
            Some("line 42"),
            Some("Deployment runs from the Quokkaline pipeline."),
            "quality",
        )
        .expect("quoted source");
    store
        .attach_source(
            &memory.id,
            Some(&document.id),
            Some("appendix B"),
            None,
            "quality",
        )
        .expect("locator-only source");
    store.reindex(&embedder).expect("reindex");

    let result = store
        .hybrid_search(
            &RetrievalQuery {
                include_sources: true,
                ..RetrievalQuery::for_text("Quokkaline pipeline")
            },
            &embedder,
        )
        .expect("search");
    assert_eq!(result.hits[0].memory.id, memory.id);
    let sources = &result.hits[0].sources;
    assert_eq!(sources.len(), 2);
    assert!(sources
        .iter()
        .all(|source| source.document_id.as_deref() == Some(document.id.as_str())));
    let locators: Vec<&str> = sources
        .iter()
        .filter_map(|source| source.locator.as_deref())
        .collect();
    assert!(locators.contains(&"line 42"));
    assert!(locators.contains(&"appendix B"));

    let context = store
        .assemble_context(
            &ContextRequest::new("Quokkaline deployment pipeline").with_budget(2_000),
            &HeuristicTokenizer,
            &embedder,
        )
        .expect("assemble context");
    assert!(context
        .sections
        .iter()
        .any(|section| section.document_id.as_deref() == Some(document.id.as_str())));
    assert!(context
        .sections
        .iter()
        .any(|section| section.label == "source" && section.content.contains("appendix B")));
}

#[test]
fn memory_update_correctness() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();

    let mut new = NewMemory::new(
        MemoryKind::Project,
        "The zephyrquay deployment target was the Kyoto office.",
    );
    new.tags = vec!["deployment".to_string()];
    let memory = store.create_memory(&new, "quality").expect("memory");
    store.reindex(&embedder).expect("first reindex");

    let before = store
        .hybrid_search(
            &RetrievalQuery::for_text("zephyrquay").with_limit(5),
            &embedder,
        )
        .expect("search before");
    assert_eq!(before.hits[0].memory.id, memory.id);

    let patch = MemoryPatch {
        content: Some("The marigoldwharf deployment target is the Osaka warehouse.".to_string()),
        change_note: Some("moved target".to_string()),
        ..Default::default()
    };
    let updated = store
        .update_memory(&memory.id, &patch, "quality")
        .expect("update");
    assert_eq!(updated.revision, 2);
    assert_eq!(
        updated.content,
        "The marigoldwharf deployment target is the Osaka warehouse."
    );

    let report = store.reindex(&embedder).expect("second reindex");
    assert_eq!(report.fts_updated, 1);
    assert_eq!(report.embeddings_updated, 1);

    // The new content is retrievable through the lexical channel.
    let after_new = store
        .hybrid_search(
            &RetrievalQuery::for_text("marigoldwharf").with_limit(5),
            &embedder,
        )
        .expect("search new");
    assert_eq!(after_new.hits[0].memory.id, memory.id);
    assert!(after_new.hits[0].channels.iter().any(|c| c == "fts"));

    // The old wording no longer matches this memory in FTS or substring search.
    let after_old = store
        .hybrid_search(
            &RetrievalQuery::for_text("zephyrquay").with_limit(5),
            &embedder,
        )
        .expect("search old");
    assert!(after_old
        .hits
        .iter()
        .all(|hit| hit.memory.id != memory.id
            || !hit.channels.iter().any(|channel| channel == "fts")));
    assert!(store
        .search_memories("zephyrquay", 10)
        .expect("substring search")
        .is_empty());

    // Revision history keeps the old and the new snapshot.
    let revisions = store.memory_revisions(&memory.id).expect("revisions");
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0].revision, 2);
    assert_eq!(revisions[0].change_kind, "update");
    assert_eq!(revisions[0].note.as_deref(), Some("moved target"));
    assert_eq!(
        revisions[0].snapshot.content,
        "The marigoldwharf deployment target is the Osaka warehouse."
    );
    assert_eq!(revisions[1].revision, 1);
    assert_eq!(revisions[1].change_kind, "create");
    assert_eq!(
        revisions[1].snapshot.content,
        "The zephyrquay deployment target was the Kyoto office."
    );
}

#[test]
fn graph_consistency_and_ambiguous_alias() {
    let mut store = setup();
    let vault = seed_vault(&mut store);

    let issues = store.validate_graph().expect("validate graph");
    assert!(issues.is_empty(), "unexpected graph issues: {issues:?}");

    let neighborhood = store
        .graph_neighborhood(&vault.entity("bangkok"), 2)
        .expect("neighborhood");
    assert!(neighborhood.entities.len() >= 2);
    assert!(!neighborhood.relationships.is_empty());

    // An alias that collides with another entity's primary name is ambiguous.
    let mut ambiguous = NewEntity::new("Bangkok Metropolis", "place");
    ambiguous.aliases = vec!["Bangkok".to_string()];
    store
        .create_entity(&ambiguous, "quality")
        .expect("ambiguous entity");

    let issues = store.validate_graph().expect("validate graph again");
    assert!(issues
        .iter()
        .any(|issue| { issue.kind == "ambiguous_alias" && issue.detail.contains("bangkok") }));
}

#[test]
fn token_reduction_under_budget() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let vault = seed_vault(&mut store);
    store.reindex(&embedder).expect("reindex");

    let tokenizer = HeuristicTokenizer;
    let all = store
        .list_memories(&MemoryFilter {
            limit: 1_000,
            ..MemoryFilter::default()
        })
        .expect("list memories");
    assert_eq!(all.len(), 30);
    let full_tokens: usize = all
        .iter()
        .map(|memory| tokenizer.count(&memory.content))
        .sum();

    let mut request =
        ContextRequest::new("Rust ownership borrowing memory safety").with_budget(400);
    request.max_memories = 6;
    request.include_sources = false;
    let context = store
        .assemble_context(&request, &tokenizer, &embedder)
        .expect("assemble context");

    let ratio = context.tokens_used as f64 / full_tokens as f64;
    println!(
        "token reduction: full={full_tokens} context={} budget=400 ratio={ratio:.2}",
        context.tokens_used
    );

    assert!(context.tokens_used <= 400);
    assert!(
        ratio < 0.5,
        "context used {:.0}% of all memory tokens",
        ratio * 100.0
    );
    let included: HashSet<String> = context.memory_ids().into_iter().collect();
    assert!(
        included.contains(&vault.memory("rust_ownership"))
            || included.contains(&vault.memory("rust_borrow")),
        "context must include a relevant Rust memory"
    );
}

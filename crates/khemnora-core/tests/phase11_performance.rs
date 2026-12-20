//! Phase 11 knowledge-intelligence performance harness.
//!
//! Synthetic, multilingual, file-backed vault. Ignored by default because it is
//! a measurement, not a correctness gate. The printed table is the result; the
//! assertions only guard against pathological slowdowns.
//!
//! Environment:
//! - `KHEMNORA_P11_MEMORIES` (default 10_000)
//! - `KHEMNORA_P11_CLAIMS` (default 1_000)
//!
//! Run:
//! `cargo test --release -p khemnora-core --test phase11_performance -- --ignored --nocapture`
//! For 100K memories:
//! `$env:KHEMNORA_P11_MEMORIES=100000; cargo test --release ...`

use std::time::{Duration, Instant};

use khemnora_core::{
    KnowledgeRelationFilter, KnowledgeSubjectKind, MemoryKind, NewClaim, NewEntity, NewMemory,
    Store,
};
use sysinfo::{ProcessesToUpdate, System};
use tempfile::TempDir;

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn process_memory_bytes() -> Option<u64> {
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let pid = sysinfo::get_current_pid().ok()?;
    system.process(pid).map(|process| process.memory())
}

fn database_bytes(path: &std::path::Path) -> u64 {
    let main = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let wal = std::fs::metadata(path.with_extension("db-wal"))
        .map(|meta| meta.len())
        .unwrap_or(0);
    main + wal
}

const ENGLISH: &[&str] = &[
    "Rust ownership keeps memory safe without a garbage collector",
    "Bangkok street food is famous for noodles and sticky rice",
    "SQLite stores relational data in a single portable file",
    "KHEMNORA assembles task context from ranked memories",
    "The retrieval index fuses full-text and vector channels",
];

const THAI: &[&str] = &[
    "กรุงเทพเป็นเมืองหลวงของประเทศไทย",
    "ภาษาไทยเขียนโดยไม่มีช่องว่างระหว่างคำ",
    "ความจำระยะยาวช่วยให้บริบทของงานคงอยู่",
];

fn memory_content(index: usize) -> String {
    if index.is_multiple_of(4) {
        format!(
            "บันทึกที่ {index}: {} และมีรายละเอียดเพิ่มเติม",
            THAI[index % THAI.len()]
        )
    } else {
        format!(
            "Record {index}: {}. Extra detail keeps the text realistic.",
            ENGLISH[index % ENGLISH.len()]
        )
    }
}

#[test]
#[ignore = "Phase 11 knowledge-intelligence performance harness (10K/100K/1M)"]
fn phase11_knowledge_harness() {
    let count = env_usize("KHEMNORA_P11_MEMORIES", 10_000).max(2);
    let claim_count = env_usize("KHEMNORA_P11_CLAIMS", 1_000).min(count).max(1);
    let directory = TempDir::new().expect("tempdir");
    let path = directory.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    println!("Phase 11 harness: {count} memories, {claim_count} claims");

    // ---------------------------------------------------------------- seeding
    let insert_started = Instant::now();
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        // Inject known duplicate and near-duplicate pairs so the scan metrics
        // are not measuring an empty result set.
        let content = if index % 1_000 == 998 {
            format!("near duplicate pair-{} alpha marker", index / 2)
        } else if index % 1_000 == 999 {
            format!("near duplicate pair-{} beta marker", (index - 1) / 2)
        } else if index % 500 == 499 {
            memory_content(index - 1)
        } else {
            memory_content(index)
        };
        let mut new = NewMemory::new(MemoryKind::ALL[index % MemoryKind::ALL.len()], content);
        new.tags = vec![
            format!("topic-{}", index % 32),
            format!("lang-{}", index % 3),
        ];
        new.importance = (index % 10) as f64 / 9.0;
        if index % 10 == 0 {
            new.valid_from = Some("2024-01-01T00:00:00Z".to_string());
        }
        ids.push(store.create_memory(&new, "bench").expect("memory").id);
    }
    let insert_ms = millis(insert_started.elapsed());
    let after_seed_bytes = database_bytes(&path);

    let claim_started = Instant::now();
    let mut claim_ids = Vec::with_capacity(claim_count);
    for (index, memory_id) in ids.iter().enumerate().take(claim_count) {
        let year = 2020 + index % 5;
        let mut draft = NewClaim::new(
            format!("Subject {}", index % 100),
            "employees",
            format!("{}", 100 + index % 40),
        )
        .with_memory(memory_id)
        .with_number((100 + index % 40) as f64, "people")
        .with_validity(
            Some(format!("{year}-01-01T00:00:00Z")),
            Some(format!("{}-01-01T00:00:00Z", year + 1)),
        );
        // Every fifth claim uses a different unit, which must never be called a
        // contradiction.
        if index % 5 == 0 {
            draft.object_unit = Some("percent".to_string());
        }
        claim_ids.push(store.add_claim(&draft, "bench").expect("claim").id);
    }
    // Claims whose valid window covers the harness instant, so temporal lookup
    // returns rows instead of only measuring an empty scan.
    for (index, memory_id) in ids.iter().enumerate().take(100) {
        store
            .add_claim(
                &NewClaim::new(format!("Subject {index}"), "status", "active")
                    .with_memory(memory_id)
                    .with_validity(
                        Some("2020-01-01T00:00:00Z".to_string()),
                        Some("2030-01-01T00:00:00Z".to_string()),
                    ),
                "bench",
            )
            .expect("temporal claim");
    }
    let claim_ms = millis(claim_started.elapsed());

    // ------------------------------------------------------- entity resolution
    let entity_started = Instant::now();
    for index in 0..100 {
        store
            .create_entity(
                &NewEntity::new(format!("Org {index}"), "organization"),
                "bench",
            )
            .expect("entity");
    }
    let entity_create_ms = millis(entity_started.elapsed());
    let resolution_started = Instant::now();
    let mut resolved = 0usize;
    for index in 0..500 {
        let resolution = store
            .resolve_entity_explained(&format!("Org {}", index % 120), Some("organization"))
            .expect("resolve");
        if !matches!(resolution, khemnora_core::EntityResolution::None) {
            resolved += 1;
        }
    }
    let resolution_ms = millis(resolution_started.elapsed()) / 500.0;

    // ----------------------------------------------------------- integrity
    let exact_started = Instant::now();
    let exact = store.find_exact_duplicate_groups(100).expect("exact");
    let exact_ms = millis(exact_started.elapsed());

    let normalized_started = Instant::now();
    let normalized = store
        .find_normalized_duplicate_groups(100)
        .expect("normalized");
    let normalized_ms = millis(normalized_started.elapsed());

    let near_started = Instant::now();
    let near = store
        .find_near_duplicate_candidates(0.3, 100)
        .expect("near");
    let near_ms = millis(near_started.elapsed());

    let relations_started = Instant::now();
    let claim_pairs = store.analyze_claim_relations(10_000).expect("claims");
    let relations_ms = millis(relations_started.elapsed());
    let contradictions = claim_pairs
        .iter()
        .filter(|pair| pair.relation == khemnora_core::KnowledgeRelationKind::Contradicts)
        .count();
    let temporally_different = claim_pairs
        .iter()
        .filter(|pair| pair.relation == khemnora_core::KnowledgeRelationKind::TemporallyDistinct)
        .count();
    let uncertain = claim_pairs
        .iter()
        .filter(|pair| pair.relation == khemnora_core::KnowledgeRelationKind::Uncertain)
        .count();

    // ---------------------------------------------------------- temporal read
    let now = khemnora_core::now_rfc3339();
    let temporal_started = Instant::now();
    let mut temporal_hits = 0usize;
    for _ in 0..100 {
        temporal_hits += store.claims_at(&now, None, 100).expect("claims_at").len();
    }
    let temporal_ms = millis(temporal_started.elapsed()) / 100.0;

    // --------------------------------------------------------- persistence
    let persist_started = Instant::now();
    let report = store
        .persist_integrity_candidates(0.5, 500, 0)
        .expect("persist");
    let persist_ms = millis(persist_started.elapsed());
    let relation_count = store
        .list_knowledge_relations(&KnowledgeRelationFilter {
            subject_kind: Some(KnowledgeSubjectKind::Memory),
            subject_id: Some(ids[0].clone()),
            limit: 100,
            ..Default::default()
        })
        .expect("relations")
        .len();

    // ------------------------------------------------------- consolidation
    let merge_started = Instant::now();
    let pair_count = 20.min(count / 2);
    let mut merges = 0usize;
    for index in 0..pair_count {
        let target = &ids[index * 2];
        let member = ids[index * 2 + 1].clone();
        let preview = store
            .preview_memory_consolidation(target, std::slice::from_ref(&member))
            .expect("preview");
        if !preview.conflicts.is_empty() {
            continue;
        }
        let proposal = store
            .propose_memory_consolidation(target, &[member], "bench", "bench")
            .expect("propose");
        store
            .review_consolidation_proposal(&proposal.id, true, "bench")
            .expect("approve");
        store
            .apply_consolidation(&proposal.id, "bench")
            .expect("apply");
        store
            .revert_consolidation(&proposal.id, "bench")
            .expect("revert");
        merges += 1;
    }
    let merge_ms = millis(merge_started.elapsed());
    let per_merge_ms = if merges == 0 {
        0.0
    } else {
        merge_ms / merges as f64
    };

    // ---------------------------------------------------------------- job
    let job_started = Instant::now();
    let job = store
        .create_knowledge_job(
            khemnora_core::KnowledgeJobKind::IntegrityScan,
            100,
            Some(2),
            "bench",
        )
        .expect("job");
    let job = store
        .run_knowledge_job(&job.id, Some(2), "bench")
        .expect("run job");
    let job_ms = millis(job_started.elapsed());

    // ------------------------------------------------------------- report
    let memory = process_memory_bytes().unwrap_or(0);
    println!("--- Phase 11 metrics -------------------------------------------");
    println!("memories:                     {count}");
    println!("claims:                       {}", claim_ids.len());
    println!("seed insert:                  {insert_ms:.1} ms");
    println!("claim insert:                 {claim_ms:.1} ms");
    println!("entity create (100):          {entity_create_ms:.1} ms");
    println!("entity resolve (avg):         {resolution_ms:.3} ms ({resolved}/500 matched)");
    println!(
        "exact duplicate scan:         {exact_ms:.1} ms ({} groups)",
        exact.len()
    );
    println!(
        "normalized duplicate scan:    {normalized_ms:.1} ms ({} groups)",
        normalized.len()
    );
    println!(
        "near-duplicate scan:          {near_ms:.1} ms ({} pairs)",
        near.len()
    );
    println!(
        "claim relation analysis:      {relations_ms:.1} ms ({} pairs)",
        claim_pairs.len()
    );
    println!("  contradictions:             {contradictions}");
    println!("  temporally different:       {temporally_different}");
    println!("  uncertain:                  {uncertain}");
    println!("temporal query (avg):         {temporal_ms:.3} ms ({temporal_hits} hits / 100)");
    println!("persist candidates:           {persist_ms:.1} ms ({} persisted, {relation_count} relations for one memory)", report.persisted);
    println!("consolidation round trip:     {merge_ms:.1} ms ({merges} merges, {per_merge_ms:.2} ms each)");
    println!(
        "knowledge job (2 batches):    {job_ms:.1} ms (status {})",
        job.status.as_str()
    );
    println!("database after seed:          {after_seed_bytes} bytes");
    println!(
        "database now:                 {} bytes",
        database_bytes(&path)
    );
    println!("process memory:               {memory} bytes");
    println!("----------------------------------------------------------------");

    assert!(insert_ms > 0.0);
    assert!(resolution_ms < 5_000.0);
    assert!(near_ms < 60_000.0);
    assert!(relations_ms < 60_000.0);
    assert!(merges > 0);
    assert!(store.get_memory(&ids[0]).expect("read").is_some());
}

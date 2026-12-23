//! Corpus-level measurement of the entity/alias retrieval channel.
//!
//! Each query names an alias that appears in no memory text. Before the
//! entities are linked the query has no lexical or dense overlap, so a hit can
//! only come from the entity channel. The same corpus is measured before and
//! after linking, and the run is repeated to prove the ranking is deterministic.

use std::collections::BTreeSet;

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    Embedder, MemoryKind, NewEntity, NewMemory, RetrievalQuery, SearchMode, Store,
};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn measure(store: &Store, queries: &[(String, String)], embedder: &dyn Embedder) -> (f64, f64) {
    let mut recall = 0.0;
    let mut mrr = 0.0;
    for (query, expected) in queries {
        let result = store
            .hybrid_search(
                &RetrievalQuery::for_text(query.clone()).with_limit(10),
                embedder,
            )
            .expect("search");
        let rank = result
            .hits
            .iter()
            .position(|hit| &hit.memory.id == expected)
            .map(|index| index + 1);
        if let Some(rank) = rank {
            if rank <= 5 {
                recall += 1.0;
            }
            mrr += 1.0 / rank as f64;
        }
        let ids: BTreeSet<&str> = result
            .hits
            .iter()
            .map(|hit| hit.memory.id.as_str())
            .collect();
        assert_eq!(ids.len(), result.hits.len(), "a memory was returned twice");
    }
    let count = queries.len() as f64;
    (recall / count, mrr / count)
}

#[test]
fn alias_channel_improves_recall_without_duplicates_and_is_deterministic() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let count = 20usize;

    let mut memories = Vec::new();
    let mut entities = Vec::new();
    let mut queries = Vec::new();
    for index in 0..count {
        // The memory text shares no term with its query.
        let memory = store
            .create_memory(
                &NewMemory::new(
                    MemoryKind::Semantic,
                    format!("Ledger entry {index} was reviewed locally"),
                ),
                "test",
            )
            .expect("memory");
        let entity = store
            .create_entity(
                &NewEntity::new(format!("Vendor {index}"), "organization"),
                "test",
            )
            .expect("entity");
        store
            .add_entity_alias(
                &entity.id,
                &format!("V{index}"),
                "abbreviation",
                None,
                0.9,
                None,
                "test",
            )
            .expect("alias");
        queries.push((format!("V{index} contract"), memory.id.clone()));
        memories.push(memory);
        entities.push(entity);
    }
    store.reindex(&embedder).expect("reindex");

    let (before_recall, before_mrr) = measure(&store, &queries, &embedder);
    for (memory, entity) in memories.iter().zip(entities.iter()) {
        store
            .link_memory_entity(&memory.id, &entity.id, "subject", "test")
            .expect("link");
    }

    let (after_recall, after_mrr) = measure(&store, &queries, &embedder);
    let (repeat_recall, repeat_mrr) = measure(&store, &queries, &embedder);

    assert!(
        after_recall > before_recall,
        "entity channel did not improve recall: before {before_recall:.2}, after {after_recall:.2}"
    );
    assert!(
        after_recall >= 0.9,
        "expected most alias queries to resolve, got {after_recall:.2}"
    );
    assert!(after_mrr > before_mrr);
    assert_eq!(after_recall, repeat_recall, "ranking is not deterministic");
    assert_eq!(after_mrr, repeat_mrr, "ranking is not deterministic");
}

fn linked(store: &mut Store, entity_id: &str, content: &str) -> khemnora_core::Memory {
    let memory = store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("memory");
    store
        .link_memory_entity(&memory.id, entity_id, "subject", "test")
        .expect("link");
    memory
}

#[test]
fn multilingual_entity_names_and_aliases_match_without_transliteration() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let cases = [
        ("บริษัท อะเคม", "organization", "อะเคม", "บันทึกการเงินท้องถิ่น"),
        ("東京支社", "organization", "東京", "現地の記録"),
        ("서울 지사", "organization", "서울", "현지 기록"),
        ("上海分公司", "organization", "上海", "本地记录"),
    ];

    let mut expected = Vec::new();
    for (index, (name, entity_type, alias, content)) in cases.iter().enumerate() {
        let entity = store
            .create_entity(&NewEntity::new(*name, *entity_type), "test")
            .expect("entity");
        store
            .add_entity_alias(
                &entity.id,
                alias,
                "translation",
                Some("und"),
                0.9,
                None,
                "test",
            )
            .expect("alias");
        let memory = linked(&mut store, &entity.id, content);
        expected.push((alias.to_string(), memory.id, index));
    }

    for (alias, memory_id, _) in &expected {
        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text(alias.clone())
                },
                &embedder,
            )
            .expect("search");
        let hit = result
            .hits
            .iter()
            .find(|hit| &hit.memory.id == memory_id)
            .unwrap_or_else(|| panic!("alias {alias} did not retrieve {memory_id}"));
        assert!(hit.channels.iter().any(|channel| channel == "entity"));
        assert_eq!(hit.entity_matches, vec![alias.clone()]);
    }
}

#[test]
fn removed_alias_stops_matching_while_the_primary_name_still_does() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let entity = store
        .create_entity(&NewEntity::new("Acme Holdings", "organization"), "test")
        .expect("entity");
    store
        .add_entity_alias(&entity.id, "OldCo", "alias", None, 0.8, None, "test")
        .expect("alias");
    let memory = linked(&mut store, &entity.id, "Quarterly filing was reviewed");

    let before = store
        .hybrid_search(
            &RetrievalQuery {
                mode: SearchMode::Lexical,
                ..RetrievalQuery::for_text("OldCo")
            },
            &embedder,
        )
        .expect("search before");
    assert!(before
        .hits
        .iter()
        .any(|hit| hit.memory.id == memory.id && hit.entity_matches == vec!["OldCo".to_string()]));

    assert!(store
        .remove_entity_alias(&entity.id, "OldCo", "test")
        .expect("remove alias"));
    let after = store
        .hybrid_search(
            &RetrievalQuery {
                mode: SearchMode::Lexical,
                ..RetrievalQuery::for_text("OldCo")
            },
            &embedder,
        )
        .expect("search after");
    assert!(after.hits.iter().all(|hit| hit.entity_matches.is_empty()));

    let primary = store
        .hybrid_search(
            &RetrievalQuery {
                mode: SearchMode::Lexical,
                ..RetrievalQuery::for_text("Acme Holdings")
            },
            &embedder,
        )
        .expect("search primary");
    assert!(primary.hits.iter().any(|hit| hit.memory.id == memory.id));
}

#[test]
fn many_entities_with_duplicate_aliases_stay_bounded_deduplicated_and_deterministic() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let mut memories = Vec::new();
    for index in 0..40 {
        let entity = store
            .create_entity(
                &NewEntity::new(format!("Shared Vendor {index:02}"), "organization"),
                "test",
            )
            .expect("entity");
        store
            .add_entity_alias(
                &entity.id,
                "Shared Ledger",
                "alias",
                None,
                0.7,
                None,
                "test",
            )
            .expect("alias");
        memories.push(linked(
            &mut store,
            &entity.id,
            &format!("Bounded ledger memory {index}"),
        ));
    }

    let run = || {
        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("Shared Ledger").with_limit(100)
                },
                &embedder,
            )
            .expect("search");
        result
            .hits
            .iter()
            .filter(|hit| !hit.entity_matches.is_empty())
            .map(|hit| (hit.memory.id.clone(), hit.entity_matches.clone()))
            .collect::<Vec<_>>()
    };
    let first = run();
    let second = run();
    assert_eq!(
        first, second,
        "entity channel ordering is not deterministic"
    );
    assert!(!first.is_empty());
    // MAX_ENTITY_MATCHES is 32; the channel must stay bounded even with 40
    // equally named entities.
    assert!(first.len() <= 32, "entity channel returned {}", first.len());
    let ids: BTreeSet<&str> = first.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids.len(), first.len(), "a memory was returned twice");
    assert!(memories
        .iter()
        .any(|memory| first.iter().any(|(id, _)| id == &memory.id)));
}

#[test]
fn a_direct_lexical_hit_outranks_an_entity_only_hit() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let lexical = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "zebra crossing procedure"),
            "test",
        )
        .expect("lexical memory");
    let entity = store
        .create_entity(&NewEntity::new("Zebra", "project"), "test")
        .expect("entity");
    // This memory contains none of the query terms: only the entity channel
    // can connect it to "zebra".
    let entity_only = linked(&mut store, &entity.id, "Annual budget review");
    store.reindex(&embedder).expect("reindex");

    let result = store
        .hybrid_search(
            &RetrievalQuery {
                mode: SearchMode::Lexical,
                ..RetrievalQuery::for_text("zebra")
            },
            &embedder,
        )
        .expect("search");
    let rank = |id: &str| result.hits.iter().position(|hit| hit.memory.id == id);
    let lexical_rank = rank(&lexical.id).expect("lexical hit");
    let entity_rank = rank(&entity_only.id).expect("entity hit");
    assert!(
        lexical_rank < entity_rank,
        "entity-only hit outranked a direct lexical hit: lexical {lexical_rank}, entity {entity_rank}"
    );
}

#[test]
fn partial_tokens_do_not_create_false_entity_links() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let entity = store
        .create_entity(&NewEntity::new("Release Train", "project"), "test")
        .expect("entity");
    let memory = linked(
        &mut store,
        &entity.id,
        "The deployment calendar is internal",
    );

    let partial = store
        .hybrid_search(
            &RetrievalQuery {
                mode: SearchMode::Lexical,
                ..RetrievalQuery::for_text("release")
            },
            &embedder,
        )
        .expect("partial search");
    assert!(partial.hits.iter().all(|hit| hit.entity_matches.is_empty()));

    let exact = store
        .hybrid_search(
            &RetrievalQuery {
                mode: SearchMode::Lexical,
                ..RetrievalQuery::for_text("Release Train")
            },
            &embedder,
        )
        .expect("exact search");
    assert!(exact
        .hits
        .iter()
        .any(|hit| hit.memory.id == memory.id
            && hit.entity_matches == vec!["Release Train".to_string()]));
}

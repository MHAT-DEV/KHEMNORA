//! Corpus-level measurement of the entity/alias retrieval channel.
//!
//! Each query names an alias that appears in no memory text. Before the
//! entities are linked the query has no lexical or dense overlap, so a hit can
//! only come from the entity channel. The same corpus is measured before and
//! after linking, and the run is repeated to prove the ranking is deterministic.

use std::collections::BTreeSet;

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{Embedder, MemoryKind, NewEntity, NewMemory, RetrievalQuery, Store};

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

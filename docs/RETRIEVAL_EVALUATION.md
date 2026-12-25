# Retrieval quality evaluation (v0.5.1 development)

`knowledge_engine::evaluation` provides a reproducible framework for measuring
Knowledge Engine retrieval quality over curated ground truth. It does not
invent relevance or substitute synthetic scores.

## API

- `KnowledgeEvaluationDataset` / `KnowledgeEvaluationCase`: query, expected
  repository-relative paths, expected symbol names, negative flag and
  description.
- `evaluate_dataset(engine, dataset, k) -> KnowledgeEvaluationReport`.
- `compare_engines(engines, dataset, k)`: run labelled engines on the same
  dataset.
- Metrics: `precision_at_k` (denominator `k`), `recall_at_k`, `mrr`,
  `ndcg_at_k` (binary relevance), `exact_symbol_accuracy` (expected symbols
  present in top-k hit symbols or exact-symbol channel), `provenance_accuracy`
  (top-k hit provenance re-verified through `read_document`),
  `duplicate_rate`, `source_coverage`, `negative_accuracy`, latency, and
  per-case matched/missed paths, first relevant rank and top hits.

## Curated dataset

The integration test `knowledge_engine_v051::retrieval_quality_evaluation_reports_reproducible_metrics_and_comparisons`
uses `knowledge-engine-v051-curated` (11 cases over a 7-file synthetic
repository):

- exact symbol lookup (`rank`, `get`)
- code structure / symbol semantics
- documentation retrieval
- design pattern retrieval
- design token retrieval (design category, hybrid)
- cross-file relationship
- conceptual semantic search
- TypeScript UI code retrieval
- Python evaluator code retrieval
- negative nonsense query

Brain memory retrieval is also covered by the curated
`knowledge_engine_v051::brain_memory_retrieval_curated_metrics_and_provenance`
test (3 memories): recall@3 = 1.000, MRR = 1.000, provenance accuracy = 1.000,
automatic promotion = false. The existing
`knowledge_engine::combined_brain_retrieval_separates_channels_and_never_promotes`
test additionally verifies channel separation and explicit promotion provenance.

## Actual measured results

Command:

```
cargo test -p khemnora-core --test knowledge_engine_v051 --no-default-features \
  retrieval_quality_evaluation_reports_reproducible_metrics_and_comparisons -- --nocapture
```

Local Windows x86_64 debug test build, k=5:

| Configuration | Precision@5 | Recall@5 | MRR | NDCG@5 | Exact symbol | Provenance | Duplicate | Negative |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Lexical baseline (AST off, hashed) | 0.220 | 1.000 | 0.850 | 0.889 | 1.000 | 1.000 | 0.000 | 0.000 |
| AST-enhanced + hashed fallback | 0.220 | 1.000 | 0.850 | 0.889 | 1.000 | 1.000 | 0.000 | 0.000 |
| AST-enhanced + mock learned provider | 0.220 | 1.000 | 0.900 | 0.926 | 1.000 | 1.000 | 0.000 | 0.000 |

Mean query latency was 5.6-5.8 ms. The AST configuration has no measurable
retrieval-quality delta over the lexical baseline on this dataset; its
measurable gains are structural (line/column ranges, parents, imports,
references, parser provenance). The mock provider improved MRR/NDCG on the
semantic cases; it is a deterministic test provider, not a learned model
quality claim.

### Failed / notable cases

- `negative-nonsense` failed in all three configurations: the query returned
  `web/ui.ts` (and `tools/eval.py` for the mock provider) because the retrieval
  pipeline currently has no relevance threshold or empty-result gate. This is
  reported honestly by `negative_accuracy = 0.0`.
- Exact-symbol cases passed in all configurations (`exact_symbol_accuracy =
  1.000`) because lexical extraction already captured those methods on this
  fixture; AST adds ranges/parents/provenance.
- Provenance re-verification passed for every top-k hit
  (`provenance_accuracy = 1.000`).

## Limitations

- One small synthetic dataset; metrics are not a claim about arbitrary real
  repositories.
- Learned local embedding quality is NOT TESTED because no local GGUF model is
  installed; only hashed and mock providers were compared.
- Brain memory retrieval quality is measured on a small 3-case curated set
  (recall@3 = 1.0, MRR = 1.0); broader memory datasets are not yet included.
- A real learned local embedding model was not available, so learned semantic
  quality remains NOT TESTED; only hashed and mock providers were compared.

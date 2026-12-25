# Knowledge Engine query cache (v0.5.1 development)

## Architecture

The per-engine-instance query cache was replaced with a process-wide bounded
shared cache (`knowledge_engine::search::shared_cache`). Compatible engine
instances in the same process and process root share results; different engine
roots are isolated by a root scope hash.

The cache key includes:

- root scope hash
- active snapshot token (source ids, generations, revisions and snapshot
  hashes)
- embedding provider compatibility key (`provider|model_id|dimensions|learned`)
- normalized query JSON (text, exact symbol, mode, category, language, source
  filter, include-disabled and limit)

## Invalidation

- Snapshot token changes after add/update/rebuild/rollback/recovery invalidate
  entries for that root scope on read and insertion.
- Entries for other root scopes remain valid.
- Mutations clear the engine's scope explicitly; recovery clears the scope
  after repairing storage.
- Failed indexing never publishes a new snapshot token, so existing valid
  entries are not replaced by partial results.
- Provider changes produce a different cache key and a semantic-search
  compatibility error until the source is rebuilt.

## Bounds, concurrency and metrics

- Limit: 256 entries globally, LRU eviction by last-access stamp.
- Concurrency: protected by a `Mutex`; a poisoned lock degrades to a cache
  miss rather than returning corrupt data.
- Diagnostics: `EngineStatus.cache` exposes entries, limit, hits, misses,
  evictions, shared flag and distinct root scopes. `KnowledgeSearchResult`
  reports `cache_hit` and `cache_key`.

## Benchmark (actual local run, debug test binary, Windows x86_64)

Measured by `knowledge_engine_v051::cache_benchmark_prints_cold_warm_and_cross_instance_latency`
on the multi-language fixture (five files):

| Case | Mean latency |
| --- | --- |
| Cold query | 13.56 ms |
| Warm same engine instance (10 runs) | 2.34 ms |
| Warm second engine instance on same root (10 runs) | 2.31 ms |

The second engine instance hit the shared cache in all 10 runs, which the old
per-instance cache could not do. Warm latency was about 5.8x lower than cold
in this run. This is a small fixture; results are not a claim about arbitrary
repositories.

## Limitations

- Cache entries are in-process only; they are not persisted across restarts.
- Each cached result clones the result payload, so very large result sets
  still consume memory proportional to `limit` and result size.

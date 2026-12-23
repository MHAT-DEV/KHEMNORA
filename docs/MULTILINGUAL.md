# Multilingual readiness

Status: **SCOPED.** Lexical retrieval and text preparation support the eight
target languages. Cross-language *semantic* retrieval depends on a multilingual
neural model that is not installed or bundled in this repository, so it is
**BLOCKED** and explicitly outside the v0.5.0 scope (see the scope decision
below). UI translation is not evidence of multilingual AI capability.

Target languages: English, Thai, Japanese, Korean, Simplified Chinese, Spanish,
German, French.

## What is implemented

- **UI locales:** `en`, `th`, `ja`, `ko`, `zhCN`, `es`, `de`, `fr` exist under
  `apps/desktop/src/i18n/`. Translations are AI-generated first passes; a
  translated interface is not evidence of multilingual retrieval.
- **Script-aware FTS:** Thai, Han, Hiragana, Katakana and Hangul runs are
  expanded into overlapping character bigrams for both the index and the
  query (`crates/khemnora-core/src/text.rs`). Space-separated languages use
  ordinary word tokens.
- **Unicode normalization:** the derived FTS index and queries both apply
  NFKC, so full-width Latin, half-width Katakana, decomposed accents and
  Hangul Jamo match their canonical forms. The authoritative memory text is
  never rewritten. Existing vaults should run `khem index --rebuild` once,
  because rows indexed before this rule may keep the old form.
- **Lexical fallback embedding:** the default hashing embedder works for every
  script using word tokens plus character trigrams. It is a lexical signal,
  not a semantic model.
- **Neural model path:** `multilingual-e5-small` (MIT, 384 dimensions,
  `query: ` / `passage: ` prefixes) is a curated registry entry. The GGUF
  weights are deliberately not bundled or downloaded implicitly.
- **Capability checks:** `khem embeddings capability` reads GGUF metadata
  (architecture, width, context, prefixes, multilingual hint) without loading
  or claiming quality.

## Language matrix

| Language | UI strings | Lexical retrieval | Neural semantic retrieval |
| --- | --- | --- | --- |
| English | PASS | PASS (tokenized) | PARTIAL: Nomic is English-first; E5 not installed |
| Thai | PASS (AI first pass) | PASS (bigram FTS, tested) | BLOCKED: no multilingual GGUF installed |
| Japanese | PASS (AI first pass) | PASS (bigram FTS) | BLOCKED |
| Korean | PASS (AI first pass) | PASS (bigram FTS) | BLOCKED |
| Simplified Chinese | PASS (AI first pass) | PASS (bigram FTS) | BLOCKED |
| Spanish | PASS (AI first pass) | PASS (tokenized, tested) | BLOCKED |
| German | PASS (AI first pass) | PASS (tokenized, tested) | BLOCKED |
| French | PASS (AI first pass) | PASS (tokenized, tested) | BLOCKED |

Lexical tests live in `crates/khemnora-core/src/text.rs` (segmentation and
normalization) and `retrieval.rs` (`multilingual_queries_retrieve_their_own_memory`,
`compatibility_forms_match_in_fts_retrieval`).

## Model decision

`multilingual-e5-small` remains the target for cross-language retrieval:
MIT-licensed weights, 384 dimensions, a 512-token window, E5 instruction
prefixes already supported by the embedder, and documented Thai coverage.

Alternatives such as larger E5 variants or BGE-M3 were not adopted in this
milestone. They are bigger (roughly 0.5-2 GB quantized), need a distribution and
license decision, and none is installed here. No benchmark was run, so no
quality claim is made for any candidate. The decision can be revisited when a
model artifact is actually available and measured.

## Reproducible validation

Without a model (honest BLOCKED result):

```powershell
./scripts/validate-multilingual.ps1
# BLOCKED: no multilingual E5 GGUF embedding model is available.
```

With a local model:

```powershell
./scripts/validate-multilingual.ps1 -Model C:\models\multilingual-e5-small.gguf
```

The script runs the existing opt-in test:

```powershell
cargo test -p khemnora-core --test thai_retrieval multilingual_e5_cross_language_retrieval -- --ignored --nocapture
```

It reports the model's GGUF metadata (architecture, dimensions, context), then
Recall@10, MRR and NDCG@10 for the Thai/English benchmark. A run with the
hashing embedder is a lexical baseline and must never be presented as an E5
result.

## v0.5.0 scope decision

**Decision (2026-12-23): Option B - explicit lexical/English-first retrieval
scope.**

v0.5.0 supports:

- Multilingual **lexical** retrieval: NFKC normalization, script-aware bigram
  tokenization for Thai/Han/Hiragana/Katakana/Hangul, and ordinary word tokens
  for English, Spanish, German and French.
- **English-first neural** semantic retrieval when the user installs a
  supported model such as `nomic-embed-text-v1.5`. Other languages still get
  lexical retrieval, and the UI must not claim otherwise.

Multilingual **neural semantic** retrieval is not supported or validated in
v0.5.0. `multilingual-e5-small` remains a curated target, not a shipped or
tested capability.

Why this option: no multilingual E5 GGUF is present on any available machine,
no cross-language benchmark has been measured, and the model's packaging,
size, startup cost, redistribution and Windows runtime behavior have not been
validated. Downloading or bundling weights without that decision would create
a large, unmeasured dependency. Translated UI strings are not evidence of
multilingual AI capability.

Revisit when a licensed model artifact is available, installed offline, and
measured against the Thai/English benchmark with Recall@10, MRR and NDCG@10.

## Known limitations

- No multilingual neural model is present, so cross-language semantic quality
  is unmeasured.
- Thai word segmentation is dictionary-free bigram matching; it bridges word
  boundaries but does not understand grammar.
- Non-contiguous CJK phrase queries can miss: a 4-character query is matched as
  one contiguous bigram phrase. A query that is contiguous in the document
  works; an arbitrary recombination of two words may not. Prefer a longer
  contiguous fragment or a neural model for those queries.
- NFKC changes some Thai sequences (SARA AM is decomposed). Index and query use
  the same form, but old FTS rows need a rebuild.
- Retrieval quality for Spanish, German and French was checked only with the
  hashing provider, not with a multilingual transformer.
- UI translations are AI-generated first passes and have not been reviewed by
  native speakers.

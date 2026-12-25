# AST code intelligence (v0.5.1 development)

KHEMNORA 0.5.1 development adds an extensible Tree-sitter extraction layer to
the read-only Knowledge Engine. Lexical extraction remains the controlled
fallback for unsupported languages and parser failures.

## Supported parsers

The parser registry (`knowledge_engine::ast`, `PARSER_REGISTRY_VERSION =
"tree-sitter-registry-v1"`) ships these grammars:

| Language | File formats | Parser id |
| --- | --- | --- |
| Rust | `.rs` | `tree-sitter-rust` |
| TypeScript | `.ts` | `tree-sitter-typescript` |
| TSX | `.tsx` | `tree-sitter-tsx` |
| JavaScript | `.js`, `.mjs`, `.cjs` | `tree-sitter-javascript` |
| JSX | `.jsx` | `tree-sitter-javascript-jsx` |
| Python | `.py` | `tree-sitter-python` |

Unsupported languages (for example Go in the current registry) use lexical
extraction and are recorded as `extraction = "lexical_fallback"` with
`parser = "lexical"`. Documentation, markup and design files keep their
intentional lexical extraction.

## Extracted data

Each indexed source file stores syntax-level information with provenance:

- **Symbols**: functions, methods, classes, structs, enums, traits,
  interfaces, type aliases, modules, constants, statics, macros, variables and
  exported declarations where the grammar exposes them.
- **Ranges**: one-based `line` and `end_line`, zero-based UTF-8 byte columns
  `start_column` and `end_column` (Tree-sitter positions).
- **Relationships**: syntax-level `parent` (enclosing class, trait,
  implementation type or module). This is not semantic type resolution.
- **Imports and exports**: import/use/export statements stored in
  `code_imports`.
- **References**: bounded call, macro and constructor references stored in
  `code_references`. They are syntax-level references, not resolved symbols.
- **Provenance**: `parser` (`tree-sitter-rust`, `lexical`, ...) and
  `extraction` (`ast`, `lexical`, `lexical_fallback`) on every symbol, plus
  per-document extraction metadata and snapshot-level strategy metadata.

`KnowledgeEngine::status()` exposes the extraction strategy, parser registry
version and supported parsers. Per-source `last_stats` exposes AST files,
lexical fallback files, parser failures, files with syntax errors, references
and imports.

## Incremental behaviour

The existing generation-based incremental index copies unchanged documents,
symbols, references, imports, design tokens, chunks and vectors from the
previous verified snapshot. Modified, added, renamed and deleted files are
re-extracted; changed symbol data replaces the old row set. A snapshot built
with a different extraction schema version, embedding compatibility key or
missing previous metadata triggers a full rebuild rather than mixing results.

## Errors, bounds and fallback

- Syntax errors are tolerated: valid declarations in a partial tree are still
  extracted, `syntax_errors` is recorded, and `had_syntax_errors` is true.
- A parser panic is caught at the extraction boundary and reported as a
  parser failure; the indexer falls back to lexical extraction for that file.
- Unsupported languages fall back to lexical extraction explicitly.
- Limits: source file size and total bytes come from `IndexLimits`; the AST
  walker additionally caps symbols per file (2,000), references (500),
  imports (200), visited nodes (200,000) and recursion depth (128). Files that
  hit a cap are marked truncated in extraction output.
- Source code is never executed, compiled, loaded as a library or evaluated.
- Secret, binary, image, symlink and unsafe-source exclusion policies run
  before extraction and are unchanged.

## Reindexing

`EXTRACTION_SCHEMA_VERSION` and `KNOWLEDGE_SCHEMA_VERSION` are `2` for this
development line. Snapshots created by v0.5.0 (schema/extraction version 1)
are rejected by the existing verification checks; rebuild each source with
`khem brain source rebuild <source>` (or the desktop **Update** action) after
upgrading. The primary vault schema remains v13 and is not changed.

## Limitations

- Syntax-level relationships only; no type checking, name resolution, call
  graph resolution across files or compiler diagnostics.
- Parser registry coverage is the six grammars listed above.
- Language-specific node rules are curated; grammar upgrades may require
  updating declaration mappings.

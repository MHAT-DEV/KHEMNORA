//! Read-only retrieval: FTS5/BM25, dense vector ranking, exact symbol lookup,
//! reciprocal-rank fusion and generation-bound query caching.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::embedding::{cosine_similarity, decode_vector};
use crate::error::{KhemnoraError, Result};
use crate::knowledge_engine::embedding_provider::KnowledgeEmbeddingProvider;
use crate::knowledge_engine::storage::{
    check_active_snapshot_identity, meta_value, open_snapshot_read_only,
};
use crate::knowledge_engine::types::{
    CacheStatus, CodeImport, CodeReference, DesignToken, DocumentView, KnowledgeCategory,
    KnowledgeHit, KnowledgeSearchMode, KnowledgeSearchQuery, KnowledgeSearchResult, Provenance,
    SnapshotSummary, SourceManifest, SymbolMatch,
};

const RRF_K: f64 = 60.0;
const CACHE_LIMIT: usize = 256;
const CANDIDATE_POOL_MIN: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedSearch {
    scope: String,
    snapshot_token: String,
    result: KnowledgeSearchResult,
    stamp: u64,
}

#[derive(Debug, Default)]
pub(crate) struct QueryCache {
    entries: HashMap<String, CachedSearch>,
    stamp: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub limit: usize,
}

impl QueryCache {
    fn get(
        &mut self,
        key: &str,
        scope: &str,
        snapshot_token: &str,
    ) -> Option<KnowledgeSearchResult> {
        let Some(entry) = self.entries.get_mut(key) else {
            self.misses += 1;
            return None;
        };
        if entry.scope != scope || entry.snapshot_token != snapshot_token {
            self.entries.remove(key);
            self.misses += 1;
            return None;
        }
        self.stamp += 1;
        entry.stamp = self.stamp;
        let mut result = entry.result.clone();
        result.cache_hit = true;
        self.hits += 1;
        Some(result)
    }

    fn insert(
        &mut self,
        key: String,
        scope: String,
        snapshot_token: String,
        result: KnowledgeSearchResult,
    ) {
        self.stamp += 1;
        // Stale generations for this engine scope are never useful again.
        // Entries belonging to other roots remain valid in the shared cache.
        self.entries
            .retain(|_, entry| entry.scope != scope || entry.snapshot_token == snapshot_token);
        self.entries.insert(
            key,
            CachedSearch {
                scope,
                snapshot_token,
                result,
                stamp: self.stamp,
            },
        );
        let limit = if self.limit == 0 {
            CACHE_LIMIT
        } else {
            self.limit
        };
        while self.entries.len() > limit {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.stamp)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
            self.evictions += 1;
        }
    }

    pub(crate) fn clear_scope(&mut self, scope: &str) {
        self.entries.retain(|_, entry| entry.scope != scope);
    }

    pub(crate) fn status(&self) -> CacheStatus {
        let mut scopes: Vec<&str> = self
            .entries
            .values()
            .map(|entry| entry.scope.as_str())
            .collect();
        scopes.sort_unstable();
        scopes.dedup();
        CacheStatus {
            entries: self.entries.len(),
            limit: if self.limit == 0 {
                CACHE_LIMIT
            } else {
                self.limit
            },
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            shared: true,
            scopes: scopes.len(),
        }
    }
}

/// Process-wide bounded shared query cache. Cache keys include the engine
/// root scope, active snapshot token, embedding provider identity, normalized
/// query and retrieval parameters; entries from different roots never collide.
pub(crate) fn shared_cache() -> &'static Mutex<QueryCache> {
    static SHARED_CACHE: OnceLock<Mutex<QueryCache>> = OnceLock::new();
    SHARED_CACHE.get_or_init(|| {
        Mutex::new(QueryCache {
            entries: HashMap::new(),
            stamp: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
            limit: CACHE_LIMIT,
        })
    })
}

pub(crate) fn cache_scope(root: &Path) -> String {
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(b"knowledge-cache-scope-v1\0");
    hasher.update(canonical.to_string_lossy().as_bytes());
    hex::encode(hasher.finalize())
}

pub(crate) fn cache_status() -> CacheStatus {
    shared_cache()
        .lock()
        .map(|cache| cache.status())
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
struct ActiveSource {
    manifest: SourceManifest,
    summary: SnapshotSummary,
    snapshot_token: String,
}

#[derive(Debug, Clone)]
struct DocRow {
    doc_id: i64,
    path: String,
    language: String,
    category: KnowledgeCategory,
    title: String,
    content: String,
    line_count: u32,
    license: Option<String>,
    provenance: Provenance,
}

impl DocRow {
    fn from_row(
        source: &ActiveSource,
        row: &rusqlite::Row<'_>,
        offset: usize,
    ) -> rusqlite::Result<Self> {
        let category_text: String = row.get(offset + 4)?;
        let category = category_text
            .parse::<KnowledgeCategory>()
            .unwrap_or(KnowledgeCategory::Other);
        let provenance_json: String = row.get(offset + 9)?;
        let provenance =
            serde_json::from_str::<Provenance>(&provenance_json).unwrap_or_else(|_| Provenance {
                source_id: source.manifest.source_id.clone(),
                source_name: source.manifest.name.clone(),
                origin: source.manifest.origin.clone(),
                revision: source.summary.revision.clone(),
                generation: source.summary.generation,
                path: row.get::<_, String>(offset + 1).unwrap_or_default(),
                content_hash: String::new(),
                license: row.get::<_, Option<String>>(offset + 8).unwrap_or(None),
                index_revision: format!(
                    "{}:{}",
                    source.manifest.source_id, source.summary.generation
                ),
                trust: "external_untrusted".to_string(),
            });
        Ok(Self {
            doc_id: row.get(offset)?,
            path: row.get(offset + 1)?,
            language: row.get(offset + 2)?,
            category,
            title: row.get(offset + 5)?,
            content: row.get(offset + 6)?,
            line_count: row.get::<_, i64>(offset + 7)?.max(1) as u32,
            license: row.get(offset + 8)?,
            provenance,
        })
    }
}

struct Candidate {
    source_index: usize,
    doc: DocRow,
    bm25: Option<f64>,
    vector: Option<f64>,
    vector_chunk: Option<(u32, u32, String)>,
    exact_matches: Vec<SymbolMatch>,
    exact_rank_score: f64,
    channels: Vec<String>,
    fused: f64,
}

fn fts_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' {
            current.push(c);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens.truncate(16);
    tokens
}

fn fts_match_expression(text: &str) -> Option<String> {
    let tokens = fts_tokens(text);
    if tokens.is_empty() {
        return None;
    }
    Some(
        tokens
            .iter()
            .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}

fn filter_clause(alias: &str) -> String {
    format!(
        " AND (?2 IS NULL OR {alias}.category = ?2 OR (?2 = 'design' AND EXISTS (SELECT 1 FROM design_tokens dt WHERE dt.document_id = {alias}.id)))
          AND (?3 IS NULL OR {alias}.language = ?3)"
    )
}

fn category_param(query: &KnowledgeSearchQuery) -> Option<&'static str> {
    query.category.map(|category| category.as_str())
}

fn read_symbols(conn: &rusqlite::Connection, doc_id: i64) -> Result<Vec<SymbolMatch>> {
    let mut stmt = conn.prepare(
        "SELECT name, kind, signature, line, exported, end_line, start_column, end_column, parent, parser, extraction
         FROM symbols WHERE document_id = ?1 ORDER BY line, id",
    )?;
    let rows = stmt.query_map([doc_id], |row| {
        let line = row.get::<_, i64>(3)?.max(1) as u32;
        Ok(SymbolMatch {
            name: row.get(0)?,
            kind: row.get(1)?,
            signature: row.get(2)?,
            line,
            exported: row.get::<_, i64>(4)? != 0,
            end_line: row.get::<_, i64>(5)?.max(line as i64) as u32,
            start_column: row.get::<_, i64>(6)?.max(0) as u32,
            end_column: row.get::<_, i64>(7)?.max(0) as u32,
            parent: row.get(8)?,
            parser: row.get(9)?,
            extraction: row.get(10)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_references(conn: &rusqlite::Connection, doc_id: i64) -> Result<Vec<CodeReference>> {
    let mut stmt = conn.prepare(
        "SELECT name, kind, line, column FROM code_references
         WHERE document_id = ?1 ORDER BY line, column, id",
    )?;
    let rows = stmt.query_map([doc_id], |row| {
        Ok(CodeReference {
            name: row.get(0)?,
            kind: row.get(1)?,
            line: row.get::<_, i64>(2)?.max(1) as u32,
            column: row.get::<_, i64>(3)?.max(0) as u32,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_imports(conn: &rusqlite::Connection, doc_id: i64) -> Result<Vec<CodeImport>> {
    let mut stmt = conn.prepare(
        "SELECT module, kind, line FROM code_imports
         WHERE document_id = ?1 ORDER BY line, id",
    )?;
    let rows = stmt.query_map([doc_id], |row| {
        Ok(CodeImport {
            module: row.get(0)?,
            kind: row.get(1)?,
            line: row.get::<_, i64>(2)?.max(1) as u32,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_design_tokens(conn: &rusqlite::Connection, doc_id: i64) -> Result<Vec<DesignToken>> {
    let mut stmt = conn.prepare(
        "SELECT kind, name, value, line FROM design_tokens
         WHERE document_id = ?1 ORDER BY line, id",
    )?;
    let rows = stmt.query_map([doc_id], |row| {
        Ok(DesignToken {
            kind: row.get(0)?,
            name: row.get(1)?,
            value: row.get(2)?,
            line: row.get::<_, i64>(3)?.max(1) as u32,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn load_lexical(
    conn: &rusqlite::Connection,
    active: &ActiveSource,
    query: &KnowledgeSearchQuery,
    pool: usize,
    candidates: &mut HashMap<(usize, String), Candidate>,
    source_index: usize,
) -> Result<()> {
    let Some(text) = query.text.as_deref() else {
        return Ok(());
    };
    let Some(expression) = fts_match_expression(text) else {
        return Ok(());
    };
    let sql = format!(
        "SELECT d.id, d.path, d.language, d.format, d.category, d.title, d.content, d.line_count,
                d.license, d.provenance_json, bm25(documents_fts) AS rank
         FROM documents_fts
         JOIN documents d ON d.id = documents_fts.rowid
         WHERE documents_fts MATCH ?1 {} 
         ORDER BY rank ASC, d.path ASC
         LIMIT ?4",
        filter_clause("d")
    );
    let mut stmt = conn.prepare(&sql)?;
    let category = category_param(query);
    let language = query.language.as_deref();
    let rows = stmt.query_map(
        params![expression, category, language, pool as i64],
        |row| Ok((DocRow::from_row(active, row, 0)?, row.get::<_, f64>(10)?)),
    )?;
    for row in rows {
        let (doc, rank) = row?;
        let key = (source_index, doc.path.clone());
        let entry = candidates.entry(key).or_insert_with(|| Candidate {
            source_index,
            doc,
            bm25: None,
            vector: None,
            vector_chunk: None,
            exact_matches: Vec::new(),
            exact_rank_score: 0.0,
            channels: Vec::new(),
            fused: 0.0,
        });
        entry.bm25 = Some(rank);
    }
    Ok(())
}

fn load_exact(
    conn: &rusqlite::Connection,
    active: &ActiveSource,
    query: &KnowledgeSearchQuery,
    pool: usize,
    candidates: &mut HashMap<(usize, String), Candidate>,
    source_index: usize,
) -> Result<()> {
    let Some(symbol) = query
        .exact_symbol
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    let sql = format!(
        "SELECT d.id, d.path, d.language, d.format, d.category, d.title, d.content, d.line_count,
                d.license, d.provenance_json, s.name, s.kind, s.signature, s.line, s.exported,
                s.end_line, s.start_column, s.end_column, s.parent, s.parser, s.extraction
         FROM symbols s
         JOIN documents d ON d.id = s.document_id
         WHERE s.name = ?1 COLLATE NOCASE {}
         ORDER BY (s.name = ?1) DESC, d.path ASC, s.line ASC
         LIMIT ?4",
        filter_clause("d")
    );
    let mut stmt = conn.prepare(&sql)?;
    let category = category_param(query);
    let language = query.language.as_deref();
    let rows = stmt.query_map(params![symbol, category, language, pool as i64], |row| {
        let line = row.get::<_, i64>(13)?.max(1) as u32;
        Ok((
            DocRow::from_row(active, row, 0)?,
            SymbolMatch {
                name: row.get(10)?,
                kind: row.get(11)?,
                signature: row.get(12)?,
                line,
                exported: row.get::<_, i64>(14)? != 0,
                end_line: row.get::<_, i64>(15)?.max(line as i64) as u32,
                start_column: row.get::<_, i64>(16)?.max(0) as u32,
                end_column: row.get::<_, i64>(17)?.max(0) as u32,
                parent: row.get(18)?,
                parser: row.get(19)?,
                extraction: row.get(20)?,
            },
        ))
    })?;
    for row in rows {
        let (doc, symbol_match) = row?;
        let key = (source_index, doc.path.clone());
        let entry = candidates.entry(key).or_insert_with(|| Candidate {
            source_index,
            doc,
            bm25: None,
            vector: None,
            vector_chunk: None,
            exact_matches: Vec::new(),
            exact_rank_score: 0.0,
            channels: Vec::new(),
            fused: 0.0,
        });
        entry.exact_rank_score = if symbol_match.name == symbol {
            1.0
        } else {
            0.5
        };
        if !entry
            .exact_matches
            .iter()
            .any(|item| item.line == symbol_match.line && item.name == symbol_match.name)
        {
            entry.exact_matches.push(symbol_match);
        }
    }
    Ok(())
}

fn load_semantic(
    conn: &rusqlite::Connection,
    active: &ActiveSource,
    query: &KnowledgeSearchQuery,
    pool: usize,
    candidates: &mut HashMap<(usize, String), Candidate>,
    source_index: usize,
    provider: &KnowledgeEmbeddingProvider,
) -> Result<()> {
    let Some(text) = query
        .text
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    else {
        return Ok(());
    };
    let query_vector = provider.embed_query(text);
    let sql = format!(
        "SELECT d.id, d.path, d.language, d.format, d.category, d.title, d.content, d.line_count,
                d.license, d.provenance_json, c.start_line, c.end_line, c.content, c.vector
         FROM chunks c
         JOIN documents d ON d.id = c.document_id
         WHERE 1 = 1 {} 
         LIMIT 50000",
        filter_clause("d")
    );
    let mut stmt = conn.prepare(&sql)?;
    let category = category_param(query);
    let language = query.language.as_deref();
    let mut best: HashMap<String, (f64, DocRow, u32, u32, String)> = HashMap::new();
    let rows = stmt.query_map(params![Option::<String>::None, category, language], |row| {
        Ok((
            DocRow::from_row(active, row, 0)?,
            row.get::<_, i64>(10)?.max(1) as u32,
            row.get::<_, i64>(11)?.max(1) as u32,
            row.get::<_, String>(12)?,
            row.get::<_, Vec<u8>>(13)?,
        ))
    })?;
    for row in rows {
        let (doc, start_line, end_line, chunk, blob) = row?;
        let vector = decode_vector(&blob);
        let score = cosine_similarity(&query_vector, &vector);
        if score <= 0.0 || !score.is_finite() {
            continue;
        }
        let replace = best
            .get(&doc.path)
            .map(|(current, ..)| score > *current)
            .unwrap_or(true);
        if replace {
            best.insert(doc.path.clone(), (score, doc, start_line, end_line, chunk));
        }
    }
    let mut ranked: Vec<_> = best.into_values().collect();
    ranked.sort_by(|left, right| right.0.partial_cmp(&left.0).unwrap_or(Ordering::Equal));
    ranked.truncate(pool);
    for (score, doc, start_line, end_line, chunk) in ranked {
        let key = (source_index, doc.path.clone());
        let entry = candidates.entry(key).or_insert_with(|| Candidate {
            source_index,
            doc,
            bm25: None,
            vector: None,
            vector_chunk: None,
            exact_matches: Vec::new(),
            exact_rank_score: 0.0,
            channels: Vec::new(),
            fused: 0.0,
        });
        entry.vector = Some(score.clamp(0.0, 1.0));
        entry.vector_chunk = Some((start_line, end_line, chunk));
    }
    Ok(())
}

fn snippet_for(candidate: &Candidate, query: &KnowledgeSearchQuery) -> (String, u32, u32) {
    if let Some((start, end, chunk)) = &candidate.vector_chunk {
        return (truncate_snippet(chunk, 1200), *start, *end);
    }
    if let Some(symbol) = candidate.exact_matches.first() {
        let start = symbol.line.saturating_sub(3).max(1) as usize;
        let end = symbol.line as usize + 6;
        let lines: Vec<&str> = candidate.doc.content.lines().collect();
        let end = end.min(lines.len());
        if start <= end && start > 0 {
            let snippet = lines[start - 1..end].join("\n");
            return (truncate_snippet(&snippet, 1200), start as u32, end as u32);
        }
    }
    if let Some(text) = query.text.as_deref() {
        let tokens = fts_tokens(text);
        let lower_tokens: Vec<String> = tokens
            .iter()
            .map(|token| token.to_ascii_lowercase())
            .collect();
        for (index, line) in candidate.doc.content.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            if lower_tokens.iter().any(|token| lower.contains(token)) {
                let lines: Vec<&str> = candidate.doc.content.lines().collect();
                let start = index.saturating_sub(2);
                let end = (index + 5).min(lines.len());
                let snippet = lines[start..end].join("\n");
                return (
                    truncate_snippet(&snippet, 1200),
                    start as u32 + 1,
                    end as u32,
                );
            }
        }
    }
    (
        truncate_snippet(&candidate.doc.content, 600),
        1,
        candidate.doc.line_count.min(20),
    )
}

fn truncate_snippet(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut output: String = value.chars().take(max_chars).collect();
    output.push_str("...");
    output
}

fn rrf_increment(
    candidates: &mut [Candidate],
    get_score: impl Fn(&Candidate) -> Option<f64>,
    channel: &str,
) {
    let mut ranked: Vec<(usize, f64)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| get_score(candidate).map(|score| (index, score)))
        .collect();
    if ranked.is_empty() {
        return;
    }
    ranked.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(Ordering::Equal)
            .then(left.0.cmp(&right.0))
    });
    for (rank, (index, _)) in ranked.into_iter().enumerate() {
        candidates[index].fused += 1.0 / (RRF_K + (rank as f64 + 1.0));
        candidates[index].channels.push(channel.to_string());
    }
}

fn collect_active(
    root: &Path,
    manifests: Vec<SourceManifest>,
    query: &KnowledgeSearchQuery,
) -> Result<Vec<(ActiveSource, rusqlite::Connection)>> {
    let mut active = Vec::new();
    for manifest in manifests {
        if !query.include_disabled && !manifest.enabled {
            continue;
        }
        if let Some(source_id) = query.source_id.as_deref() {
            if manifest.source_id != source_id {
                continue;
            }
        }
        if manifest.active_generation.is_none() {
            if query.source_id.as_deref() == Some(manifest.source_id.as_str()) {
                return Err(KhemnoraError::NotFound(format!(
                    "knowledge source `{}` has no active snapshot",
                    manifest.source_id
                )));
            }
            continue;
        }
        let (summary, db_path) =
            check_active_snapshot_identity(root, &manifest).map_err(|error| {
                KhemnoraError::Invalid(format!(
                    "knowledge source `{}` failed snapshot identity checks: {error}",
                    manifest.source_id
                ))
            })?;
        let conn = open_snapshot_read_only(&db_path)?;
        let snapshot_token = format!(
            "{}:{}:{}",
            manifest.source_id, summary.generation, summary.db_sha256
        );
        active.push((
            ActiveSource {
                manifest,
                summary,
                snapshot_token,
            },
            conn,
        ));
    }
    if let Some(source_id) = query.source_id.as_deref() {
        if active.is_empty() {
            return Err(KhemnoraError::NotFound(format!(
                "knowledge source `{source_id}` was not found or is disabled"
            )));
        }
    }
    Ok(active)
}

pub(crate) fn execute_search(
    root: &Path,
    manifests: Vec<SourceManifest>,
    raw_query: &KnowledgeSearchQuery,
    provider: &KnowledgeEmbeddingProvider,
) -> Result<KnowledgeSearchResult> {
    let started = Instant::now();
    let provider_info = provider.ensure_ready();
    let provider_key = provider_info.compatibility_key();
    let cache = shared_cache();
    let scope = cache_scope(root);
    let query = raw_query.normalized();
    let text = query
        .text
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let symbol = query
        .exact_symbol
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if text.is_none() && symbol.is_none() {
        return Err(KhemnoraError::Invalid(
            "knowledge search requires text, an exact symbol or both".to_string(),
        ));
    }
    let mut normalized_query = query.clone();
    normalized_query.text = text.map(|value| value.to_string());
    normalized_query.exact_symbol = symbol.map(|value| value.to_string());

    let active = collect_active(root, manifests, &normalized_query)?;
    let lexical = normalized_query.mode != KnowledgeSearchMode::Semantic;
    let semantic = normalized_query.mode != KnowledgeSearchMode::Lexical;
    if semantic {
        for (source, conn) in &active {
            let compatibility = meta_value(conn, "embedding_compatibility")?;
            if compatibility.as_deref() != Some(provider_key.as_str()) {
                return Err(KhemnoraError::Invalid(format!(
                    "knowledge snapshot for `{}` has embedding identity `{}` but the active provider is `{}`; rebuild the source before semantic search",
                    source.manifest.source_id,
                    compatibility.unwrap_or_else(|| "unknown".to_string()),
                    provider_key
                )));
            }
        }
    }
    let snapshot_token = active
        .iter()
        .map(|(source, _)| source.snapshot_token.as_str())
        .collect::<Vec<_>>()
        .join("|");
    let query_json = serde_json::to_vec(&normalized_query)?;
    let mut key_hasher = Sha256::new();
    key_hasher.update(b"knowledge-search-cache-v2\0");
    key_hasher.update(scope.as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(snapshot_token.as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(provider_key.as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(&query_json);
    let cache_key = hex::encode(key_hasher.finalize());

    if let Ok(mut guard) = cache.lock() {
        if let Some(hit) = guard.get(&cache_key, &scope, &snapshot_token) {
            return Ok(hit);
        }
    }

    let pool = (normalized_query.limit.max(1) * 10).clamp(CANDIDATE_POOL_MIN, 500);
    let mut candidates: HashMap<(usize, String), Candidate> = HashMap::new();
    for (source_index, (source, conn)) in active.iter().enumerate() {
        if lexical && text.is_some() {
            load_lexical(
                conn,
                source,
                &normalized_query,
                pool,
                &mut candidates,
                source_index,
            )?;
        }
        if symbol.is_some() {
            load_exact(
                conn,
                source,
                &normalized_query,
                pool,
                &mut candidates,
                source_index,
            )?;
        }
        if semantic && text.is_some() {
            load_semantic(
                conn,
                source,
                &normalized_query,
                pool,
                &mut candidates,
                source_index,
                provider,
            )?;
        }
    }

    let mut list: Vec<Candidate> = candidates.into_values().collect();
    // Deterministic starting order before fusion.
    list.sort_by(|left, right| {
        left.doc
            .path
            .cmp(&right.doc.path)
            .then(left.source_index.cmp(&right.source_index))
    });
    if lexical && text.is_some() {
        // BM25 is lower-is-better; negate so the shared ranker sees higher-is-better.
        rrf_increment(
            &mut list,
            |candidate| candidate.bm25.map(|value| -value),
            "lexical",
        );
    }
    if symbol.is_some() {
        rrf_increment(
            &mut list,
            |candidate| {
                if candidate.exact_matches.is_empty() {
                    None
                } else {
                    Some(candidate.exact_rank_score)
                }
            },
            "exact_symbol",
        );
    }
    if semantic && text.is_some() {
        rrf_increment(&mut list, |candidate| candidate.vector, "semantic");
    }

    let max_fused = list
        .iter()
        .map(|candidate| candidate.fused)
        .fold(0.0f64, f64::max);
    list.sort_by(|left, right| {
        right
            .fused
            .partial_cmp(&left.fused)
            .unwrap_or(Ordering::Equal)
            .then(left.source_index.cmp(&right.source_index))
            .then(left.doc.path.cmp(&right.doc.path))
    });
    let total_candidates = list.len();
    list.truncate(normalized_query.limit);

    let mut hits = Vec::with_capacity(list.len());
    for candidate in list {
        let (source, conn) = &active[candidate.source_index];
        let symbols = read_symbols(conn, candidate.doc.doc_id)?;
        let design_tokens = read_design_tokens(conn, candidate.doc.doc_id)?;
        let (snippet, line_start, line_end) = snippet_for(&candidate, &normalized_query);
        let mut channels = candidate.channels.clone();
        channels.sort();
        channels.dedup();
        let provenance = Provenance {
            source_id: source.manifest.source_id.clone(),
            source_name: source.manifest.name.clone(),
            origin: source.manifest.origin.clone(),
            revision: source.summary.revision.clone(),
            generation: source.summary.generation,
            path: candidate.doc.path.clone(),
            content_hash: candidate.doc.provenance.content_hash.clone(),
            license: candidate
                .doc
                .license
                .clone()
                .or_else(|| source.manifest.license.clone()),
            index_revision: format!(
                "{}:{}",
                source.manifest.source_id, source.summary.generation
            ),
            trust: "external_untrusted".to_string(),
        };
        let score = if max_fused > 0.0 {
            (candidate.fused / max_fused).clamp(0.0, 1.0)
        } else {
            0.0
        };
        hits.push(KnowledgeHit {
            provenance,
            language: candidate.doc.language.clone(),
            category: candidate.doc.category,
            title: candidate.doc.title.clone(),
            snippet,
            line_start,
            line_end,
            score,
            fused_score: candidate.fused,
            bm25_rank: candidate.bm25,
            vector_similarity: candidate.vector,
            exact_symbol: if candidate.exact_matches.is_empty() {
                None
            } else {
                normalized_query.exact_symbol.clone()
            },
            channels,
            symbols,
            design_tokens,
            read_only: true,
            untrusted_content: true,
        });
    }

    let index_revision = active
        .iter()
        .map(|(source, _)| {
            format!(
                "{}:{}:{}",
                source.manifest.source_id, source.summary.generation, source.summary.revision
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let result = KnowledgeSearchResult {
        hits,
        candidate_count: total_candidates,
        sources_searched: active.len(),
        cache_hit: false,
        cache_key: cache_key.clone(),
        index_revision,
        read_only: true,
    };
    if let Ok(mut guard) = cache.lock() {
        guard.insert(cache_key, scope, snapshot_token, result.clone());
    }
    let _ = started;
    Ok(result)
}

pub(crate) fn read_document(
    root: &Path,
    manifest: &SourceManifest,
    path: &str,
) -> Result<DocumentView> {
    let path = path.trim().replace('\\', "/");
    if path.is_empty()
        || path.starts_with('/')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(KhemnoraError::Invalid(format!(
            "unsafe knowledge document path `{path}`"
        )));
    }
    let (summary, db_path) = check_active_snapshot_identity(root, manifest)?;
    let conn = open_snapshot_read_only(&db_path)?;
    let row = conn
        .query_row(
            "SELECT id, path, language, format, category, title, content, line_count, license, provenance_json
             FROM documents WHERE path = ?1",
            [path.as_str()],
            |row| {
                Ok((
                    DocRow::from_row(
                        &ActiveSource {
                            manifest: manifest.clone(),
                            summary: summary.clone(),
                            snapshot_token: String::new(),
                        },
                        row,
                        0,
                    )?,
                ))
            },
        )
        .map(|(doc,)| doc);
    let doc = match row {
        Ok(doc) => doc,
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            return Err(KhemnoraError::NotFound(format!(
                "document `{path}` is not in the active snapshot of `{}`",
                manifest.source_id
            )));
        }
        Err(error) => return Err(error.into()),
    };
    let symbols = read_symbols(&conn, doc.doc_id)?;
    let references = read_references(&conn, doc.doc_id)?;
    let imports = read_imports(&conn, doc.doc_id)?;
    let design_tokens = read_design_tokens(&conn, doc.doc_id)?;
    let mut provenance = doc.provenance;
    provenance.generation = summary.generation;
    provenance.revision = summary.revision;
    Ok(DocumentView {
        provenance,
        language: doc.language,
        category: doc.category,
        title: doc.title,
        content: doc.content,
        line_count: doc.line_count,
        symbols,
        references,
        imports,
        design_tokens,
        read_only: true,
        untrusted_content: true,
    })
}

/// Direct read-only probe used by diagnostics and tests. Writes must fail.
pub(crate) fn probe_read_only(path: &Path) -> Result<bool> {
    let conn = open_snapshot_read_only(path)?;
    let result = conn.execute(
        "INSERT INTO meta (key, value) VALUES ('__khemnora_ro_probe__', 'x')",
        [],
    );
    match result {
        Ok(_) => Ok(false),
        Err(error) => {
            let text = error.to_string().to_ascii_lowercase();
            Ok(text.contains("readonly")
                || text.contains("read-only")
                || text.contains("attempt to write"))
        }
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use crate::knowledge_engine::types::{KnowledgeCategory, KnowledgeHit, Provenance};

    fn result_for(path: &str) -> KnowledgeSearchResult {
        KnowledgeSearchResult {
            hits: vec![KnowledgeHit {
                provenance: Provenance {
                    source_id: "src_test".to_string(),
                    source_name: "test".to_string(),
                    origin: "local".to_string(),
                    revision: "abc".to_string(),
                    generation: 1,
                    path: path.to_string(),
                    content_hash: "hash".to_string(),
                    license: None,
                    index_revision: "src_test:1".to_string(),
                    trust: "external_untrusted".to_string(),
                },
                language: "rust".to_string(),
                category: KnowledgeCategory::Code,
                title: path.to_string(),
                snippet: String::new(),
                line_start: 1,
                line_end: 1,
                score: 1.0,
                fused_score: 1.0,
                bm25_rank: None,
                vector_similarity: None,
                exact_symbol: None,
                channels: Vec::new(),
                symbols: Vec::new(),
                design_tokens: Vec::new(),
                read_only: true,
                untrusted_content: true,
            }],
            candidate_count: 1,
            sources_searched: 1,
            cache_hit: false,
            cache_key: String::new(),
            index_revision: "src_test:1".to_string(),
            read_only: true,
        }
    }

    #[test]
    fn cache_is_bounded_evicts_lru_and_isolates_scopes() {
        let mut cache = QueryCache {
            limit: 2,
            ..QueryCache::default()
        };
        cache.insert(
            "a".into(),
            "scope-a".into(),
            "token-1".into(),
            result_for("a"),
        );
        cache.insert(
            "b".into(),
            "scope-a".into(),
            "token-1".into(),
            result_for("b"),
        );
        // Touch "a" so "b" becomes the least recently used entry.
        assert!(cache.get("a", "scope-a", "token-1").is_some());
        cache.insert(
            "c".into(),
            "scope-b".into(),
            "token-1".into(),
            result_for("c"),
        );
        assert_eq!(cache.status().entries, 2);
        assert_eq!(cache.status().evictions, 1);
        assert!(cache.get("a", "scope-a", "token-1").is_some());
        assert!(cache.get("b", "scope-a", "token-1").is_none());
        assert!(cache.get("c", "scope-b", "token-1").is_some());
        // Same key from another scope never returns the wrong result.
        assert!(cache.get("c", "scope-a", "token-1").is_none());
        assert_eq!(cache.status().scopes, 1);
        assert_eq!(cache.status().hits, 3);
        assert!(cache.status().misses >= 2);
    }

    #[test]
    fn cache_invalidates_stale_generation_for_only_one_scope() {
        let mut cache = QueryCache::default();
        cache.insert(
            "a".into(),
            "scope-a".into(),
            "token-1".into(),
            result_for("a"),
        );
        cache.insert(
            "b".into(),
            "scope-b".into(),
            "token-1".into(),
            result_for("b"),
        );
        assert!(cache.get("a", "scope-a", "token-2").is_none());
        assert!(cache.get("a", "scope-a", "token-1").is_none());
        assert!(cache.get("b", "scope-b", "token-1").is_some());
        cache.clear_scope("scope-a");
        assert!(cache.get("b", "scope-b", "token-1").is_some());
    }
}

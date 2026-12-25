//! Repository file scanning, security filtering, lexical code/design
//! extraction and snapshot index construction.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::embedding::encode_vector;
use crate::error::{KhemnoraError, Result};
use crate::knowledge_engine::ast::{self, AstOutcome, PARSER_REGISTRY_VERSION};
use crate::knowledge_engine::embedding_provider::KnowledgeEmbeddingProvider;
use crate::knowledge_engine::storage::{
    create_staging_database, sha256_file, verify_snapshot, write_snapshot_descriptor,
};
use crate::knowledge_engine::types::{
    CodeImport, CodeReference, DesignToken, IndexStats, KnowledgeCategory, PackMetadata,
    PackRequest, Provenance, SkippedFile, SnapshotDescriptor, SnapshotSummary, SourceManifest,
    SymbolMatch, EXTRACTION_SCHEMA_VERSION, KNOWLEDGE_SCHEMA_VERSION,
};

/// Explicit extraction strategy recorded in every snapshot.
pub const EXTRACTION_STRATEGY_AST: &str = "tree-sitter-ast-with-lexical-fallback";
/// Strategy used when the caller explicitly disables AST extraction.
pub const EXTRACTION_STRATEGY_LEXICAL: &str = "lexical-only";

/// Resource ceilings applied before a repository is allowed into an index.
#[derive(Debug, Clone)]
pub struct IndexLimits {
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_depth: usize,
    pub chunk_lines: usize,
    pub max_tokens_per_file: usize,
}

impl Default for IndexLimits {
    fn default() -> Self {
        Self {
            max_files: 5_000,
            max_file_bytes: 1_048_576,
            max_total_bytes: 64 * 1024 * 1024,
            max_depth: 24,
            chunk_lines: 60,
            max_tokens_per_file: 400,
        }
    }
}

/// Lexical extractor bundle compiled once per build.
struct Extractors {
    secrets: Vec<Regex>,
    rust_fn: Regex,
    rust_item: Regex,
    js_fn: Regex,
    js_item: Regex,
    py_fn: Regex,
    py_class: Regex,
    go_fn: Regex,
    go_type: Regex,
    c_type: Regex,
    c_method: Regex,
    shell_fn: Regex,
    ps_fn: Regex,
    sql_item: Regex,
    heading: Regex,
    html_id: Regex,
    css_var: Regex,
    media_width: Regex,
    font_family: Regex,
    hex_color: Regex,
    json_kv: Regex,
    component: Regex,
    jsx_aria: Regex,
    svg_attr: Regex,
    top_key: Regex,
}

impl Extractors {
    fn new() -> Result<Self> {
        let compile = |pattern: &str| {
            Regex::new(pattern).map_err(|error| {
                KhemnoraError::Invalid(format!("invalid built-in extraction pattern: {error}"))
            })
        };
        Ok(Self {
            secrets: vec![
                compile(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")?,
                compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b")?,
                compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b")?,
                compile(r"\bAKIA[0-9A-Z]{16}\b")?,
                compile(r"\bsk-[A-Za-z0-9]{20,}\b")?,
                compile(
                    r#"(?i)\b(?:password|passwd|api[_-]?key|secret|access[_-]?token|auth[_-]?token)\b\s*[:=]\s*["'][^"'\s]{8,}["']"#,
                )?,
            ],
            rust_fn: compile(
                r"^\s*(?P<vis>pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)",
            )?,
            rust_item: compile(
                r"^\s*(?P<vis>pub(?:\([^)]*\))?\s+)?(?P<kind>struct|enum|trait|type|const|static|mod)\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)",
            )?,
            js_fn: compile(
                r"^\s*(?P<vis>export\s+)?(?:default\s+)?(?:async\s+)?function\s+(?P<name>[A-Za-z_$][A-Za-z0-9_$]*)",
            )?,
            js_item: compile(
                r"^\s*(?P<vis>export\s+)?(?:default\s+)?(?P<kind>class|interface|type|enum|const|let|var)\s+(?P<name>[A-Za-z_$][A-Za-z0-9_$]*)",
            )?,
            py_fn: compile(r"^\s*(?P<vis>async\s+)?def\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)")?,
            py_class: compile(r"^\s*class\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)")?,
            go_fn: compile(r"^\s*func\s+(?:\([^)]*\)\s*)?(?P<name>[A-Za-z_][A-Za-z0-9_]*)")?,
            go_type: compile(r"^\s*type\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)")?,
            c_type: compile(
                r"^\s*(?P<vis>(?:public|private|protected|internal|static|abstract|sealed|final|export|async|unsafe|extern|inline|\s)*)\b(?P<kind>class|interface|struct|enum|record|namespace|trait)\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)",
            )?,
            c_method: compile(
                r"^\s*(?P<vis>(?:public|private|protected|internal|static|final|abstract|virtual|override|async|extern|inline|unsafe|\s)+)[A-Za-z_][\w:<>,.\[\]*&\s]*\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*\([^;]*\)\s*(?:\{|=>|$)",
            )?,
            shell_fn: compile(
                r"^\s*(?:function\s+)?(?P<name>[A-Za-z_][A-Za-z0-9_-]*)\s*\(\s*\)\s*\{",
            )?,
            ps_fn: compile(r"^\s*function\s+(?P<name>[A-Za-z_][A-Za-z0-9_-]*)")?,
            sql_item: compile(
                r#"(?i)^\s*create\s+(?:or\s+replace\s+)?(?P<kind>table|view|function|procedure|index|trigger)\s+(?:if\s+not\s+exists\s+)?(?P<name>[`"\[]?[A-Za-z_][\w.]*)"#,
            )?,
            heading: compile(r"^(?P<hashes>#{1,6})\s+(?P<name>.+?)\s*$")?,
            html_id: compile(
                r#"<(?P<tag>[A-Za-z][A-Za-z0-9-]*)[^>]*\bid=["'](?P<name>[^"']+)["']"#,
            )?,
            css_var: compile(r"(?P<name>--[A-Za-z0-9_-]+)\s*:\s*(?P<value>[^;]+);?")?,
            media_width: compile(r"(?i)(?:min|max)-width\s*:\s*(?P<value>[0-9.]+(?:px|em|rem))")?,
            font_family: compile(r"(?i)font-family\s*:\s*(?P<value>[^;}]+)")?,
            hex_color: compile(r"#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\b")?,
            json_kv: compile(r#""(?P<key>[^"]+)"\s*:\s*(?P<value>"[^"]*"|[-0-9.]+|true|false)"#)?,
            component: compile(
                r"^\s*export\s+(?:default\s+)?(?:function|const|class)\s+(?P<name>[A-Z][A-Za-z0-9_]*)",
            )?,
            jsx_aria: compile(r#"\b(?:aria-[a-zA-Z-]+|role|alt)=["'][^"']*["']"#)?,
            svg_attr: compile(r#"(?P<name>viewBox|width|height)=["'](?P<value>[^"']+)["']"#)?,
            top_key: compile(r"^(?P<name>[A-Za-z_][A-Za-z0-9_.-]*)\s*[:=]\s*(?P<value>\S.*)$")?,
        })
    }

    fn contains_secret(&self, content: &str) -> bool {
        self.secrets.iter().any(|pattern| pattern.is_match(content))
    }
}

pub(crate) struct BuildOutcome {
    pub summary: SnapshotSummary,
    pub stats: IndexStats,
    pub skipped: Vec<SkippedFile>,
    pub license: Option<String>,
    pub languages: Vec<String>,
    pub formats: Vec<String>,
    pub pack_hint: Option<PackHint>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PackHint {
    pub name: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
}

struct WalkedFile {
    relative: String,
    absolute: PathBuf,
    size: u64,
}

fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_ignored_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | ".next"
            | "vendor"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".idea"
            | ".vscode"
            | "coverage"
    )
}

fn unsafe_name(name: &str) -> bool {
    name.is_empty()
        || name.chars().any(|c| c.is_control() || c == '\\')
        || name == "."
        || name == ".."
}

fn walk_repository(
    root: &Path,
    limits: &IndexLimits,
    skipped: &mut Vec<SkippedFile>,
) -> Result<Vec<WalkedFile>> {
    fn visit(
        dir: &Path,
        relative_prefix: &str,
        depth: usize,
        limits: &IndexLimits,
        files: &mut Vec<WalkedFile>,
        skipped: &mut Vec<SkippedFile>,
        total_bytes: &mut u64,
    ) -> Result<()> {
        if depth > limits.max_depth {
            return Err(KhemnoraError::Invalid(format!(
                "repository exceeds maximum directory depth {}",
                limits.max_depth
            )));
        }
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let file_type = entry.file_type()?;
            let raw_name = entry.file_name();
            let Some(name) = raw_name.to_str() else {
                push_skipped(skipped, relative_prefix, "non-UTF-8 filename");
                continue;
            };
            let relative = if relative_prefix.is_empty() {
                name.to_string()
            } else {
                format!("{relative_prefix}/{name}")
            };
            if unsafe_name(name) || relative.split('/').any(unsafe_name) {
                push_skipped(skipped, &relative, "unsafe filename");
                continue;
            }
            if file_type.is_symlink() {
                push_skipped(skipped, &relative, "symlink excluded");
                continue;
            }
            if file_type.is_dir() {
                if is_ignored_dir(name) {
                    continue;
                }
                visit(
                    &entry.path(),
                    &relative,
                    depth + 1,
                    limits,
                    files,
                    skipped,
                    total_bytes,
                )?;
                continue;
            }
            if !file_type.is_file() {
                push_skipped(skipped, &relative, "special file excluded");
                continue;
            }
            if files.len() >= limits.max_files {
                return Err(KhemnoraError::Invalid(format!(
                    "repository exceeds the {}-file indexing limit",
                    limits.max_files
                )));
            }
            let metadata = entry.metadata()?;
            *total_bytes = total_bytes.saturating_add(metadata.len());
            if *total_bytes > limits.max_total_bytes {
                return Err(KhemnoraError::Invalid(format!(
                    "repository exceeds the {} byte total indexing limit",
                    limits.max_total_bytes
                )));
            }
            files.push(WalkedFile {
                relative,
                absolute: entry.path(),
                size: metadata.len(),
            });
        }
        Ok(())
    }

    let mut files = Vec::new();
    let mut total = 0u64;
    visit(root, "", 0, limits, &mut files, skipped, &mut total)?;
    Ok(files)
}

fn push_skipped(skipped: &mut Vec<SkippedFile>, path: &str, reason: &str) {
    if skipped.len() < 200 {
        skipped.push(SkippedFile {
            path: path.to_string(),
            reason: reason.to_string(),
        });
    }
}

fn is_sensitive_name(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let Some(name) = lower.rsplit('/').next() else {
        return false;
    };
    if name == ".env"
        || name.starts_with(".env.")
        || matches!(
            name,
            ".npmrc"
                | ".netrc"
                | ".pypirc"
                | ".git-credentials"
                | "id_rsa"
                | "id_ed25519"
                | "id_ecdsa"
                | "credentials"
                | "credentials.json"
                | "secrets"
        )
        || name.starts_with("service-account")
    {
        return true;
    }
    matches!(
        Path::new(name).extension().and_then(|ext| ext.to_str()),
        Some("pem" | "key" | "p12" | "pfx" | "jks" | "kdbx" | "crt" | "cer")
    )
}

fn language_for(path: &str) -> (&'static str, &'static str, KnowledgeCategory) {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let ext = Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    match ext {
        "rs" => ("rust", "rust", KnowledgeCategory::Code),
        "ts" => ("typescript", "typescript", KnowledgeCategory::Code),
        "tsx" => ("typescript", "tsx", KnowledgeCategory::Code),
        "jsx" => ("javascript", "jsx", KnowledgeCategory::Code),
        "js" | "mjs" | "cjs" => ("javascript", "javascript", KnowledgeCategory::Code),
        "py" => ("python", "python", KnowledgeCategory::Code),
        "c" => ("c", "c", KnowledgeCategory::Code),
        "h" => ("c", "c", KnowledgeCategory::Code),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" => ("cpp", "cpp", KnowledgeCategory::Code),
        "cs" => ("csharp", "csharp", KnowledgeCategory::Code),
        "go" => ("go", "go", KnowledgeCategory::Code),
        "java" => ("java", "java", KnowledgeCategory::Code),
        "sql" => ("sql", "sql", KnowledgeCategory::Code),
        "sh" | "bash" | "zsh" => ("shell", "shell", KnowledgeCategory::Code),
        "ps1" | "psm1" | "psd1" => ("powershell", "powershell", KnowledgeCategory::Code),
        "html" | "htm" => ("html", "html", KnowledgeCategory::Design),
        "css" => ("css", "css", KnowledgeCategory::Design),
        "scss" | "sass" => ("scss", "scss", KnowledgeCategory::Design),
        "vue" | "svelte" => ("html", "component", KnowledgeCategory::Design),
        "svg" => ("svg", "svg", KnowledgeCategory::Design),
        "md" | "mdx" | "markdown" => ("markdown", "markdown", KnowledgeCategory::Docs),
        "json" | "jsonc" => {
            if lower.contains("token")
                || lower.contains("theme")
                || lower.contains("design")
                || lower.contains("palette")
            {
                ("json", "design-tokens", KnowledgeCategory::Design)
            } else {
                ("json", "json", KnowledgeCategory::Config)
            }
        }
        "yaml" | "yml" => ("yaml", "yaml", KnowledgeCategory::Config),
        "toml" => ("toml", "toml", KnowledgeCategory::Config),
        "txt" | "rst" => ("text", "text", KnowledgeCategory::Docs),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" => {
            ("image", "image", KnowledgeCategory::Design)
        }
        _ if name.starts_with("dockerfile") => ("docker", "dockerfile", KnowledgeCategory::Config),
        _ => ("", "", KnowledgeCategory::Other),
    }
}

fn is_image(language: &str) -> bool {
    language == "image"
}

fn detect_license(root: &Path) -> Option<String> {
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !(name.starts_with("license")
            || name.starts_with("copying")
            || name.starts_with("notice"))
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > 64 * 1024 {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        let detected = if text.contains("mit license")
            || text.contains("permission is hereby granted, free of charge")
        {
            "MIT"
        } else if text.contains("apache license") && text.contains("version 2.0") {
            "Apache-2.0"
        } else if text.contains("gnu affero general public license") {
            "AGPL-3.0"
        } else if text.contains("gnu lesser general public license") {
            "LGPL-3.0"
        } else if text.contains("gnu general public license") {
            if text.contains("version 3") {
                "GPL-3.0"
            } else {
                "GPL-2.0"
            }
        } else if text.contains("mozilla public license") {
            "MPL-2.0"
        } else if text.contains("redistribution and use in source and binary forms") {
            "BSD"
        } else if text.contains("isc license") || text.contains("permission to use, copy, modify") {
            "ISC"
        } else {
            "NOASSERTION"
        };
        return Some(detected.to_string());
    }
    None
}

fn read_pack_hint(root: &Path) -> Option<PackHint> {
    for name in ["khemnora-pack.json", "knowledge-pack.json"] {
        let path = root.join(name);
        let metadata = fs::metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() > 64 * 1024 {
            continue;
        }
        let bytes = fs::read(&path).ok()?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let text = |key: &str, max: usize| {
            value
                .get(key)
                .and_then(|item| item.as_str())
                .map(str::trim)
                .filter(|item| {
                    !item.is_empty() && item.len() <= max && !item.chars().any(char::is_control)
                })
                .map(|item| item.to_string())
        };
        return Some(PackHint {
            name: text("name", 120),
            description: text("description", 600),
            category: text("category", 60),
        });
    }
    None
}

struct CodeExtraction {
    symbols: Vec<SymbolMatch>,
    references: Vec<CodeReference>,
    imports: Vec<CodeImport>,
    method: &'static str,
    parser: String,
    parser_failure: bool,
    syntax_errors: bool,
}

fn extract_code_intelligence(
    language: &str,
    format: &str,
    category: KnowledgeCategory,
    content: &str,
    extractors: &Extractors,
    ast_enabled: bool,
) -> CodeExtraction {
    let code_like = matches!(
        category,
        KnowledgeCategory::Code | KnowledgeCategory::Config
    );
    if ast_enabled && code_like {
        match ast::extract(language, format, content) {
            AstOutcome::Extracted(extraction) => {
                let parser = extraction.parser.clone();
                let symbols = extraction
                    .symbols
                    .into_iter()
                    .map(|symbol| SymbolMatch {
                        name: symbol.name,
                        kind: symbol.kind,
                        signature: symbol.signature,
                        line: symbol.line,
                        exported: symbol.exported,
                        end_line: symbol.end_line,
                        start_column: symbol.start_column,
                        end_column: symbol.end_column,
                        parent: symbol.parent,
                        parser: parser.clone(),
                        extraction: "ast".to_string(),
                    })
                    .collect();
                let references = extraction
                    .references
                    .into_iter()
                    .map(|reference| CodeReference {
                        name: reference.name,
                        kind: reference.kind,
                        line: reference.line,
                        column: reference.column,
                    })
                    .collect();
                let imports = extraction
                    .imports
                    .into_iter()
                    .map(|import| CodeImport {
                        module: import.module,
                        kind: import.kind,
                        line: import.line,
                    })
                    .collect();
                return CodeExtraction {
                    symbols,
                    references,
                    imports,
                    method: "ast",
                    parser,
                    parser_failure: false,
                    syntax_errors: extraction.had_syntax_errors,
                };
            }
            AstOutcome::Failed(_) => {
                let symbols =
                    extract_code_symbols(language, format, content, extractors, "lexical_fallback");
                return CodeExtraction {
                    symbols,
                    references: Vec::new(),
                    imports: Vec::new(),
                    method: "lexical_fallback",
                    parser: "lexical".to_string(),
                    parser_failure: true,
                    syntax_errors: false,
                };
            }
            AstOutcome::Unsupported => {
                let symbols =
                    extract_code_symbols(language, format, content, extractors, "lexical_fallback");
                return CodeExtraction {
                    symbols,
                    references: Vec::new(),
                    imports: Vec::new(),
                    method: "lexical_fallback",
                    parser: "lexical".to_string(),
                    parser_failure: false,
                    syntax_errors: false,
                };
            }
        }
    }
    let symbols = extract_code_symbols(language, format, content, extractors, "lexical");
    CodeExtraction {
        symbols,
        references: Vec::new(),
        imports: Vec::new(),
        method: "lexical",
        parser: "lexical".to_string(),
        parser_failure: false,
        syntax_errors: false,
    }
}

fn extract_code_symbols(
    language: &str,
    format: &str,
    content: &str,
    extractors: &Extractors,
    extraction_label: &str,
) -> Vec<SymbolMatch> {
    let mut symbols = Vec::new();
    let lines: Vec<&str> = content.lines().collect();
    let mut push = |name: &str, kind: &str, line: usize, exported: bool, signature: &str| {
        let name = name.trim().trim_matches('`').trim_matches('"').trim();
        if name.is_empty() || name.len() > 200 {
            return;
        }
        let source_line = lines.get(line).copied().unwrap_or("");
        let start_column = source_line
            .chars()
            .take_while(|character| character.is_whitespace())
            .count() as u32;
        let end_column = source_line.chars().count() as u32;
        symbols.push(SymbolMatch {
            name: name.to_string(),
            kind: kind.to_string(),
            signature: truncate_chars(signature.trim(), 240),
            line: (line + 1) as u32,
            exported,
            end_line: (line + 1) as u32,
            start_column,
            end_column,
            parent: None,
            parser: "lexical".to_string(),
            extraction: extraction_label.to_string(),
        });
    };
    for (line_index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with('#')
                && language != "python"
                && language != "shell"
                && language != "powershell"
                && !trimmed.starts_with("#!")
                && format != "markdown"
        {
            // Markdown headings are handled below; comments are skipped.
            if format != "markdown" {
                continue;
            }
        }
        match language {
            "rust" => {
                if let Some(caps) = extractors.rust_fn.captures(line) {
                    let exported = caps.name("vis").is_some();
                    push(&caps["name"], "function", line_index, exported, trimmed);
                } else if let Some(caps) = extractors.rust_item.captures(line) {
                    let exported = caps.name("vis").is_some();
                    push(&caps["name"], &caps["kind"], line_index, exported, trimmed);
                }
            }
            "typescript" | "javascript" => {
                if let Some(caps) = extractors.js_fn.captures(line) {
                    push(
                        &caps["name"],
                        "function",
                        line_index,
                        caps.name("vis").is_some(),
                        trimmed,
                    );
                } else if let Some(caps) = extractors.js_item.captures(line) {
                    let kind = &caps["kind"];
                    let kind = if kind == "const" || kind == "let" || kind == "var" {
                        if trimmed.contains("=>") || trimmed.contains("function") {
                            "function"
                        } else {
                            "variable"
                        }
                    } else {
                        kind
                    };
                    push(
                        &caps["name"],
                        kind,
                        line_index,
                        caps.name("vis").is_some(),
                        trimmed,
                    );
                }
            }
            "python" => {
                if let Some(caps) = extractors.py_fn.captures(line) {
                    push(
                        &caps["name"],
                        "function",
                        line_index,
                        !caps["name"].starts_with('_'),
                        trimmed,
                    );
                } else if let Some(caps) = extractors.py_class.captures(line) {
                    push(
                        &caps["name"],
                        "class",
                        line_index,
                        !caps["name"].starts_with('_'),
                        trimmed,
                    );
                }
            }
            "go" => {
                if let Some(caps) = extractors.go_fn.captures(line) {
                    let exported = caps["name"]
                        .chars()
                        .next()
                        .map(|c| c.is_uppercase())
                        .unwrap_or(false);
                    push(&caps["name"], "function", line_index, exported, trimmed);
                } else if let Some(caps) = extractors.go_type.captures(line) {
                    let exported = caps["name"]
                        .chars()
                        .next()
                        .map(|c| c.is_uppercase())
                        .unwrap_or(false);
                    push(&caps["name"], "type", line_index, exported, trimmed);
                }
            }
            "c" | "cpp" | "csharp" | "java" => {
                if let Some(caps) = extractors.c_type.captures(line) {
                    let exported = caps
                        .name("vis")
                        .map(|m| m.as_str().contains("public") || m.as_str().contains("export"))
                        .unwrap_or(false);
                    push(&caps["name"], &caps["kind"], line_index, exported, trimmed);
                } else if let Some(caps) = extractors.c_method.captures(line) {
                    let vis = caps.name("vis").map(|m| m.as_str()).unwrap_or("");
                    let exported = vis.contains("public") || language == "c" || language == "cpp";
                    push(&caps["name"], "method", line_index, exported, trimmed);
                }
            }
            "shell" => {
                if let Some(caps) = extractors.shell_fn.captures(line) {
                    push(&caps["name"], "function", line_index, true, trimmed);
                }
            }
            "powershell" => {
                if let Some(caps) = extractors.ps_fn.captures(line) {
                    push(&caps["name"], "function", line_index, true, trimmed);
                }
            }
            "sql" => {
                if let Some(caps) = extractors.sql_item.captures(line) {
                    push(&caps["name"], &caps["kind"], line_index, true, trimmed);
                }
            }
            "markdown" => {
                if let Some(caps) = extractors.heading.captures(line) {
                    push(&caps["name"], "heading", line_index, true, trimmed);
                }
            }
            "html" | "svg" | "css" | "scss" | "json" | "yaml" | "toml" | "text" => {
                if matches!(language, "html" | "svg") {
                    for caps in extractors.html_id.captures_iter(line) {
                        push(
                            &caps["name"],
                            &format!("{}_id", &caps["tag"]),
                            line_index,
                            true,
                            trimmed,
                        );
                    }
                } else if matches!(language, "css" | "scss") {
                    if let Some(caps) = extractors.css_var.captures(line) {
                        push(&caps["name"], "css_variable", line_index, true, trimmed);
                    }
                } else if matches!(language, "json" | "yaml" | "toml") {
                    if let Some(caps) = extractors.top_key.captures(line) {
                        push(&caps["name"], "key", line_index, true, trimmed);
                    }
                }
            }
            _ => {}
        }
    }
    // Deduplicate identical (name, kind, line) entries.
    let mut seen = HashSet::new();
    symbols.retain(|symbol| seen.insert((symbol.name.clone(), symbol.kind.clone(), symbol.line)));
    symbols
}

fn analyze_token(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("color") || lower.contains("palette") || lower.contains("colour") {
        Some("color")
    } else if lower.contains("font")
        || lower.contains("typography")
        || lower.contains("type") && lower.contains("scale")
    {
        Some("font")
    } else if lower.contains("space") || lower.contains("spacing") || lower.contains("gap") {
        Some("spacing")
    } else if lower.contains("radius") || lower.contains("rounded") {
        Some("radius")
    } else if lower.contains("breakpoint") || lower.contains("screen") {
        Some("breakpoint")
    } else if lower.contains("shadow") || lower.contains("elevation") {
        Some("shadow")
    } else if lower.contains("token") || lower.contains("theme") {
        Some("token")
    } else {
        None
    }
}

fn collect_json_design_tokens(
    value: &serde_json::Value,
    path: &str,
    max: usize,
    out: &mut Vec<DesignToken>,
) {
    if out.len() >= max {
        return;
    }
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                let next = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                collect_json_design_tokens(child, &next, max, out);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                let next = format!("{path}.{index}");
                collect_json_design_tokens(child, &next, max, out);
            }
        }
        serde_json::Value::String(text) => {
            if let Some(kind) = analyze_token(path) {
                out.push(DesignToken {
                    kind: kind.to_string(),
                    name: path.to_string(),
                    value: truncate_chars(text, 200),
                    line: 1,
                });
            }
        }
        serde_json::Value::Number(number) => {
            if let Some(kind) = analyze_token(path) {
                out.push(DesignToken {
                    kind: kind.to_string(),
                    name: path.to_string(),
                    value: number.to_string(),
                    line: 1,
                });
            }
        }
        _ => {}
    }
}

fn extract_design_tokens(
    language: &str,
    format: &str,
    content: &str,
    extractors: &Extractors,
    max_tokens: usize,
) -> Vec<DesignToken> {
    let mut tokens = Vec::new();
    let json_tokens = if language == "json" {
        serde_json::from_str::<serde_json::Value>(content)
            .ok()
            .map(|value| {
                let mut collected = Vec::new();
                collect_json_design_tokens(&value, "", max_tokens, &mut collected);
                collected
            })
    } else {
        None
    };
    if let Some(json_tokens) = json_tokens {
        tokens.extend(json_tokens);
    }
    let mut add = |kind: &str, name: &str, value: &str, line: usize| {
        if tokens.len() >= max_tokens {
            return;
        }
        let name: String = name.trim().chars().take(120).collect();
        let value: String = truncate_chars(value.trim().trim_matches(['"', '\'', ';']), 200);
        if name.is_empty() || value.is_empty() {
            return;
        }
        tokens.push(DesignToken {
            kind: kind.to_string(),
            name,
            value,
            line: (line + 1) as u32,
        });
    };
    for (index, line) in content.lines().enumerate() {
        match language {
            "css" | "scss" | "svg" | "html" | "component" => {
                if matches!(language, "css" | "scss" | "svg") {
                    for caps in extractors.css_var.captures_iter(line) {
                        let kind = analyze_token(&caps["name"]).unwrap_or("css_variable");
                        add(kind, &caps["name"], &caps["value"], index);
                    }
                }
                for caps in extractors.media_width.captures_iter(line) {
                    add("breakpoint", "breakpoint", &caps["value"], index);
                }
                for caps in extractors.font_family.captures_iter(line) {
                    add("font", "font-family", &caps["value"], index);
                }
                for found in extractors.hex_color.find_iter(line) {
                    add("color", "palette", found.as_str(), index);
                }
                if language == "svg" {
                    for caps in extractors.svg_attr.captures_iter(line) {
                        let kind = if &caps["name"] == "viewBox" {
                            "svg_viewbox"
                        } else {
                            "svg_dimension"
                        };
                        add(kind, &caps["name"], &caps["value"], index);
                    }
                }
                if language == "html"
                    && (line.to_ascii_lowercase().contains("name=\"viewport\"")
                        || line.to_ascii_lowercase().contains("name='viewport'"))
                {
                    add("responsive_meta", "viewport", line.trim(), index);
                }
            }
            "json" | "yaml" | "toml" => {
                for caps in extractors.json_kv.captures_iter(line) {
                    if let Some(kind) = analyze_token(&caps["key"]) {
                        add(kind, &caps["key"], &caps["value"], index);
                    }
                }
                if let Some(caps) = extractors.top_key.captures(line) {
                    if let Some(kind) = analyze_token(&caps["name"]) {
                        add(kind, &caps["name"], &caps["value"], index);
                    }
                }
            }
            "typescript" | "javascript" => {
                if let Some(caps) = extractors.component.captures(line) {
                    add("component", &caps["name"], line.trim(), index);
                }
                if format == "tsx" || format == "jsx" {
                    for found in extractors.jsx_aria.find_iter(line) {
                        add("accessibility", "aria", found.as_str(), index);
                    }
                }
            }
            "markdown" | "text" => {}
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    tokens.retain(|token| {
        seen.insert((
            token.kind.clone(),
            token.name.clone(),
            token.value.clone(),
            token.line,
        ))
    });
    tokens
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut output: String = value.chars().take(max_chars).collect();
    output.push_str("...");
    output
}

fn title_for(path: &str, language: &str, content: &str) -> String {
    if language == "markdown" {
        for line in content.lines().take(40) {
            if let Some(heading) = line.trim().strip_prefix('#') {
                let heading = heading.trim_start_matches('#').trim();
                if !heading.is_empty() {
                    return truncate_chars(heading, 120);
                }
            }
        }
    }
    let filename = path.rsplit('/').next().unwrap_or(path);
    filename.to_string()
}

fn chunk_content(content: &str, max_lines: usize) -> Vec<(u32, u32, String)> {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return vec![(1, 1, String::new())];
    }
    let max_lines = max_lines.max(8);
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < lines.len() {
        let mut end = (start + max_lines).min(lines.len());
        let mut text = lines[start..end].join("\n");
        while text.chars().count() > 3_500 && end > start + 1 {
            end -= 1;
            text = lines[start..end].join("\n");
        }
        if text.chars().count() > 8_000 {
            text = text.chars().take(8_000).collect();
        }
        chunks.push((start as u32 + 1, end as u32, text));
        if end >= lines.len() {
            break;
        }
        start = end.saturating_sub((max_lines / 6).min(8)).max(start + 1);
    }
    chunks
}

fn create_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE meta (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );
         CREATE TABLE documents (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             source_id TEXT NOT NULL,
             revision TEXT NOT NULL,
             path TEXT NOT NULL UNIQUE,
             language TEXT NOT NULL,
             format TEXT NOT NULL,
             category TEXT NOT NULL,
             title TEXT NOT NULL,
             content_hash TEXT NOT NULL,
             content TEXT NOT NULL,
             line_count INTEGER NOT NULL,
             license TEXT,
             provenance_json TEXT NOT NULL,
             extraction_method TEXT NOT NULL DEFAULT 'lexical',
             parser TEXT NOT NULL DEFAULT 'lexical',
             parser_failure INTEGER NOT NULL DEFAULT 0,
             syntax_errors INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX idx_documents_category ON documents(category);
         CREATE INDEX idx_documents_language ON documents(language);
         CREATE TABLE chunks (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
             ordinal INTEGER NOT NULL,
             start_line INTEGER NOT NULL,
             end_line INTEGER NOT NULL,
             content TEXT NOT NULL,
             vector BLOB NOT NULL
         );
         CREATE INDEX idx_chunks_document ON chunks(document_id);
         CREATE TABLE symbols (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             kind TEXT NOT NULL,
             signature TEXT NOT NULL,
             line INTEGER NOT NULL,
             end_line INTEGER NOT NULL DEFAULT 1,
             start_column INTEGER NOT NULL DEFAULT 0,
             end_column INTEGER NOT NULL DEFAULT 0,
             exported INTEGER NOT NULL,
             parent TEXT,
             parser TEXT NOT NULL DEFAULT 'lexical',
             extraction TEXT NOT NULL DEFAULT 'lexical'
         );
         CREATE INDEX idx_symbols_name ON symbols(name COLLATE NOCASE);
         CREATE INDEX idx_symbols_document ON symbols(document_id);
         CREATE INDEX idx_symbols_parent ON symbols(parent COLLATE NOCASE);
         CREATE TABLE code_references (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             kind TEXT NOT NULL,
             line INTEGER NOT NULL,
             column INTEGER NOT NULL
         );
         CREATE INDEX idx_code_references_document ON code_references(document_id);
         CREATE INDEX idx_code_references_name ON code_references(name COLLATE NOCASE);
         CREATE TABLE code_imports (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
             module TEXT NOT NULL,
             kind TEXT NOT NULL,
             line INTEGER NOT NULL
         );
         CREATE INDEX idx_code_imports_document ON code_imports(document_id);
         CREATE TABLE design_tokens (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
             kind TEXT NOT NULL,
             name TEXT NOT NULL,
             value TEXT NOT NULL,
             line INTEGER NOT NULL
         );
         CREATE INDEX idx_design_tokens_kind ON design_tokens(kind);
         CREATE INDEX idx_design_tokens_document ON design_tokens(document_id);
         CREATE VIRTUAL TABLE documents_fts USING fts5(
             path, title, content, symbols,
             tokenize = 'unicode61'
         );",
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_document(
    conn: &Connection,
    source_id: &str,
    revision: &str,
    path: &str,
    language: &str,
    format: &str,
    category: KnowledgeCategory,
    title: &str,
    content_hash: &str,
    content: &str,
    license: Option<&str>,
    provenance: &Provenance,
    symbols: &[SymbolMatch],
    references: &[CodeReference],
    imports: &[CodeImport],
    tokens: &[DesignToken],
    chunks: &[(u32, u32, String)],
    embedder: &KnowledgeEmbeddingProvider,
    extraction_method: &str,
    parser: &str,
    parser_failure: bool,
    syntax_errors: bool,
) -> Result<i64> {
    let provenance_json = serde_json::to_string(provenance)?;
    let line_count = content.lines().count().max(1) as i64;
    conn.execute(
        "INSERT INTO documents
         (source_id, revision, path, language, format, category, title, content_hash, content, line_count, license, provenance_json, extraction_method, parser, parser_failure, syntax_errors)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            source_id,
            revision,
            path,
            language,
            format,
            category.as_str(),
            title,
            content_hash,
            content,
            line_count,
            license,
            provenance_json,
            extraction_method,
            parser,
            if parser_failure { 1 } else { 0 },
            if syntax_errors { 1 } else { 0 }
        ],
    )?;
    let document_id = conn.last_insert_rowid();
    for symbol in symbols {
        conn.execute(
            "INSERT INTO symbols
             (document_id, name, kind, signature, line, end_line, start_column, end_column, exported, parent, parser, extraction)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                document_id,
                symbol.name,
                symbol.kind,
                symbol.signature,
                symbol.line,
                symbol.end_line,
                symbol.start_column,
                symbol.end_column,
                if symbol.exported { 1 } else { 0 },
                symbol.parent,
                symbol.parser,
                symbol.extraction
            ],
        )?;
    }
    for reference in references {
        conn.execute(
            "INSERT INTO code_references (document_id, name, kind, line, column)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                document_id,
                reference.name,
                reference.kind,
                reference.line,
                reference.column
            ],
        )?;
    }
    for import in imports {
        conn.execute(
            "INSERT INTO code_imports (document_id, module, kind, line)
             VALUES (?1, ?2, ?3, ?4)",
            params![document_id, import.module, import.kind, import.line],
        )?;
    }
    for token in tokens {
        conn.execute(
            "INSERT INTO design_tokens (document_id, kind, name, value, line)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![document_id, token.kind, token.name, token.value, token.line],
        )?;
    }
    for (ordinal, (start, end, text)) in chunks.iter().enumerate() {
        let vector = encode_vector(&embedder.embed_document(text));
        conn.execute(
            "INSERT INTO chunks (document_id, ordinal, start_line, end_line, content, vector)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![document_id, ordinal as i64, start, end, text, vector],
        )?;
    }
    let symbol_text = symbols
        .iter()
        .map(|symbol| format!("{} {}", symbol.kind, symbol.name))
        .collect::<Vec<_>>()
        .join(" ");
    conn.execute(
        "INSERT INTO documents_fts (rowid, path, title, content, symbols)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![document_id, path, title, content, symbol_text],
    )?;
    Ok(document_id)
}

type ExistingDocumentRow = (
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    String,
    String,
    String,
    i64,
    i64,
);

fn try_copy_unchanged(
    conn: &Connection,
    old_path: &str,
    new_content_hash: &str,
    source_id: &str,
    revision: &str,
    old_revision: &str,
    provenance: &Provenance,
) -> Result<Option<i64>> {
    conn.execute_batch("SAVEPOINT copy_unchanged")?;
    let result = (|| -> Result<Option<i64>> {
        let row: Option<ExistingDocumentRow> = conn
            .query_row(
                "SELECT id, path, language, format, category, title, content_hash, content, line_count, license, provenance_json, extraction_method, parser, parser_failure, syntax_errors
                 FROM previous.documents WHERE path = ?1 AND content_hash = ?2",
                params![old_path, new_content_hash],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                        row.get(10)?,
                        row.get(11)?,
                        row.get(12)?,
                        row.get(13)?,
                        row.get(14)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            old_id,
            path,
            language,
            format,
            category,
            title,
            content_hash,
            content,
            line_count,
            license,
            _old_prov,
            extraction_method,
            parser,
            parser_failure,
            syntax_errors,
        )) = row
        else {
            return Ok(None);
        };
        let provenance_json = serde_json::to_string(provenance)?;
        conn.execute(
            "INSERT INTO documents
             (source_id, revision, path, language, format, category, title, content_hash, content, line_count, license, provenance_json, extraction_method, parser, parser_failure, syntax_errors)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                source_id,
                revision,
                path,
                language,
                format,
                category,
                title,
                content_hash,
                content,
                line_count,
                license,
                provenance_json,
                extraction_method,
                parser,
                parser_failure,
                syntax_errors
            ],
        )?;
        let new_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO symbols
             (document_id, name, kind, signature, line, end_line, start_column, end_column, exported, parent, parser, extraction)
             SELECT ?1, name, kind, signature, line, end_line, start_column, end_column, exported, parent, parser, extraction FROM previous.symbols WHERE document_id = ?2",
            params![new_id, old_id],
        )?;
        conn.execute(
            "INSERT INTO code_references (document_id, name, kind, line, column)
             SELECT ?1, name, kind, line, column FROM previous.code_references WHERE document_id = ?2",
            params![new_id, old_id],
        )?;
        conn.execute(
            "INSERT INTO code_imports (document_id, module, kind, line)
             SELECT ?1, module, kind, line FROM previous.code_imports WHERE document_id = ?2",
            params![new_id, old_id],
        )?;
        conn.execute(
            "INSERT INTO design_tokens (document_id, kind, name, value, line)
             SELECT ?1, kind, name, value, line FROM previous.design_tokens WHERE document_id = ?2",
            params![new_id, old_id],
        )?;
        conn.execute(
            "INSERT INTO chunks (document_id, ordinal, start_line, end_line, content, vector)
             SELECT ?1, ordinal, start_line, end_line, content, vector FROM previous.chunks WHERE document_id = ?2",
            params![new_id, old_id],
        )?;
        let symbol_text: Option<String> = conn
            .query_row(
                "SELECT symbols FROM previous.documents_fts WHERE rowid = ?1",
                params![old_id],
                |row| row.get(0),
            )
            .optional()?;
        conn.execute(
            "INSERT INTO documents_fts (rowid, path, title, content, symbols)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                new_id,
                path,
                title,
                content,
                symbol_text.unwrap_or_default()
            ],
        )?;
        // Keep the old revision marker intentionally replaced above; silence
        // unused parameter warning without affecting behavior.
        let _ = old_revision;
        Ok(Some(new_id))
    })();
    match result {
        Ok(value) => {
            conn.execute_batch("RELEASE SAVEPOINT copy_unchanged")?;
            Ok(value)
        }
        Err(_) => {
            conn.execute_batch(
                "ROLLBACK TO SAVEPOINT copy_unchanged; RELEASE SAVEPOINT copy_unchanged",
            )?;
            Ok(None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_snapshot(
    root: &Path,
    source: &SourceManifest,
    revision: &str,
    repository: &Path,
    generation: u64,
    previous_snapshot_generation: Option<u64>,
    limits: &IndexLimits,
    provider: &KnowledgeEmbeddingProvider,
    ast_enabled: bool,
    incremental: bool,
) -> Result<BuildOutcome> {
    let dir = crate::knowledge_engine::storage::snapshot_dir(root, &source.source_id, generation)?;
    fs::create_dir_all(&dir)?;
    let db_path = dir.join("knowledge.db");
    let conn = create_staging_database(&db_path)?;
    create_schema(&conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _build_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    conn.execute_batch("DROP TABLE _build_state;")?;

    let extractors = Extractors::new()?;
    let provider_info = provider.ensure_ready();
    let embedding_compatibility = provider_info.compatibility_key();
    let extraction_strategy = if ast_enabled {
        EXTRACTION_STRATEGY_AST
    } else {
        EXTRACTION_STRATEGY_LEXICAL
    };
    let mut skipped = Vec::new();
    let files = walk_repository(repository, limits, &mut skipped)?;
    let license = detect_license(repository);
    let pack_hint = read_pack_hint(repository);

    let previous_db = previous_snapshot_generation.and_then(|previous_generation| {
        let path = crate::knowledge_engine::storage::snapshot_db_path(
            root,
            &source.source_id,
            previous_generation,
        )
        .ok()?;
        let manifest = source.clone();
        verify_snapshot(root, &manifest, previous_generation)
            .ok
            .then_some(path)
    });
    let mut using_incremental = false;
    let mut old_docs: HashMap<String, String> = HashMap::new();
    if incremental {
        if let Some(previous_db) = &previous_db {
            let attach_result = conn.execute(
                "ATTACH DATABASE ?1 AS previous",
                params![previous_db.to_string_lossy()],
            );
            if attach_result.is_ok() {
                let previous_compatibility = conn
                    .query_row(
                        "SELECT value FROM previous.meta WHERE key = 'embedding_compatibility'",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .ok()
                    .flatten();
                if previous_compatibility.as_deref() == Some(embedding_compatibility.as_str()) {
                    let query = conn.prepare("SELECT path, content_hash FROM previous.documents");
                    if let Ok(mut stmt) = query {
                        if let Ok(rows) = stmt.query_map([], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                        }) {
                            for row in rows.flatten() {
                                old_docs.insert(row.0, row.1);
                            }
                            if !old_docs.is_empty() {
                                using_incremental = true;
                            }
                        }
                    }
                }
                if !using_incremental {
                    let _ = conn.execute_batch("DETACH DATABASE previous");
                }
            }
        }
    }

    let mut stats = IndexStats {
        files_scanned: files.len(),
        incremental: using_incremental,
        extraction_strategy: extraction_strategy.to_string(),
        ..IndexStats::default()
    };
    let mut languages = HashSet::new();
    let mut formats = HashSet::new();
    let mut indexed_paths = HashSet::new();

    for file in &files {
        if is_sensitive_name(&file.relative) {
            push_skipped(&mut skipped, &file.relative, "sensitive file excluded");
            stats.skipped_files += 1;
            continue;
        }
        let (language, format, category) = language_for(&file.relative);
        if language.is_empty() {
            push_skipped(&mut skipped, &file.relative, "unsupported file type");
            stats.skipped_files += 1;
            continue;
        }
        if is_image(language) {
            push_skipped(&mut skipped, &file.relative, "binary image excluded");
            stats.skipped_files += 1;
            continue;
        }
        if file.size > limits.max_file_bytes {
            push_skipped(&mut skipped, &file.relative, "file exceeds size limit");
            stats.skipped_files += 1;
            continue;
        }

        let raw_bytes = if is_image(language) {
            // Image content is not decoded or embedded; only metadata is indexed.
            None
        } else {
            let bytes = fs::read(&file.absolute)?;
            if bytes.len() as u64 > limits.max_file_bytes {
                push_skipped(&mut skipped, &file.relative, "file exceeds size limit");
                stats.skipped_files += 1;
                continue;
            }
            if bytes[..bytes.len().min(8192)].contains(&0) {
                push_skipped(&mut skipped, &file.relative, "binary content excluded");
                stats.skipped_files += 1;
                continue;
            }
            Some(bytes)
        };

        let (content, content_hash, line_count_bytes) = match &raw_bytes {
            Some(bytes) => {
                let Ok(text) = std::str::from_utf8(bytes) else {
                    push_skipped(&mut skipped, &file.relative, "non-UTF-8 content excluded");
                    stats.skipped_files += 1;
                    continue;
                };
                if extractors.contains_secret(text) {
                    push_skipped(&mut skipped, &file.relative, "possible secret detected");
                    stats.skipped_files += 1;
                    continue;
                }
                (text.to_string(), sha256_bytes(bytes), bytes.len() as u64)
            }
            None => {
                let (hash, size) = sha256_file(&file.absolute)?;
                let metadata = fs::metadata(&file.absolute)?;
                let content = format!(
                    "Image metadata (binary content not indexed)\npath: {}\nformat: {}\nsize_bytes: {}\n",
                    file.relative, format, metadata.len()
                );
                (content, hash, size)
            }
        };

        if using_incremental {
            if let Some(old_hash) = old_docs.get(&file.relative) {
                if old_hash == &content_hash {
                    let provenance = Provenance {
                        source_id: source.source_id.clone(),
                        source_name: source.name.clone(),
                        origin: source.origin.clone(),
                        revision: revision.to_string(),
                        generation,
                        path: file.relative.clone(),
                        content_hash: content_hash.clone(),
                        license: license.clone(),
                        index_revision: format!("{}:{generation}", source.source_id),
                        trust: "external_untrusted".to_string(),
                    };
                    let old_revision = source
                        .active_snapshot()
                        .map(|snapshot| snapshot.revision.as_str())
                        .unwrap_or("");
                    if try_copy_unchanged(
                        &conn,
                        &file.relative,
                        &content_hash,
                        &source.source_id,
                        revision,
                        old_revision,
                        &provenance,
                    )?
                    .is_some()
                    {
                        indexed_paths.insert(file.relative.clone());
                        stats.unchanged_files += 1;
                        stats.indexed_files += 1;
                        stats.bytes_indexed += file.size;
                        languages.insert(language.to_string());
                        formats.insert(format.to_string());
                        continue;
                    }
                }
            }
        }

        let extraction = if is_image(language) {
            CodeExtraction {
                symbols: Vec::new(),
                references: Vec::new(),
                imports: Vec::new(),
                method: "metadata",
                parser: "none".to_string(),
                parser_failure: false,
                syntax_errors: false,
            }
        } else {
            extract_code_intelligence(
                language,
                format,
                category,
                &content,
                &extractors,
                ast_enabled,
            )
        };
        let tokens = extract_design_tokens(
            language,
            format,
            &content,
            &extractors,
            limits.max_tokens_per_file,
        );
        let chunks = chunk_content(&content, limits.chunk_lines);
        let title = title_for(&file.relative, language, &content);
        let provenance = Provenance {
            source_id: source.source_id.clone(),
            source_name: source.name.clone(),
            origin: source.origin.clone(),
            revision: revision.to_string(),
            generation,
            path: file.relative.clone(),
            content_hash: content_hash.clone(),
            license: license.clone(),
            index_revision: format!("{}:{generation}", source.source_id),
            trust: "external_untrusted".to_string(),
        };
        insert_document(
            &conn,
            &source.source_id,
            revision,
            &file.relative,
            language,
            format,
            category,
            &title,
            &content_hash,
            &content,
            license.as_deref(),
            &provenance,
            &extraction.symbols,
            &extraction.references,
            &extraction.imports,
            &tokens,
            &chunks,
            provider,
            extraction.method,
            &extraction.parser,
            extraction.parser_failure,
            extraction.syntax_errors,
        )?;
        indexed_paths.insert(file.relative.clone());
        stats.indexed_files += 1;
        stats.bytes_indexed += line_count_bytes;
        languages.insert(language.to_string());
        formats.insert(format.to_string());
        if old_docs.contains_key(&file.relative) {
            stats.modified_files += 1;
        } else {
            stats.added_files += 1;
        }
    }

    if using_incremental {
        stats.deleted_files = old_docs
            .keys()
            .filter(|path| !indexed_paths.contains(*path))
            .count();
        let _ = conn.execute_batch("DETACH DATABASE previous");
    }

    // Populate meta only after all content transactions have succeeded.
    let extraction_counts: (i64, i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN extraction_method = 'ast' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN extraction_method = 'lexical_fallback' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(parser_failure), 0),
            COALESCE(SUM(syntax_errors), 0),
            (SELECT COUNT(*) FROM code_references),
            (SELECT COUNT(*) FROM code_imports)
        FROM documents",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )?;
    stats.ast_files = extraction_counts.0 as usize;
    stats.lexical_fallback_files = extraction_counts.1 as usize;
    stats.parser_failures = extraction_counts.2 as usize;
    stats.syntax_error_files = extraction_counts.3 as usize;
    stats.reference_count = extraction_counts.4 as usize;
    stats.import_count = extraction_counts.5 as usize;

    conn.execute_batch("BEGIN IMMEDIATE")?;
    let meta_rows = [
        ("schema_version", KNOWLEDGE_SCHEMA_VERSION.to_string()),
        (
            "extraction_schema_version",
            EXTRACTION_SCHEMA_VERSION.to_string(),
        ),
        ("extraction_strategy", extraction_strategy.to_string()),
        (
            "parser_registry_version",
            PARSER_REGISTRY_VERSION.to_string(),
        ),
        ("source_id", source.source_id.clone()),
        ("source_name", source.name.clone()),
        ("origin", source.origin.clone()),
        ("revision", revision.to_string()),
        ("generation", generation.to_string()),
        ("created_at", crate::now_rfc3339()),
        ("embedding_provider", provider_info.provider.clone()),
        ("embedding_model", provider_info.model_id.clone()),
        ("embedding_dimensions", provider_info.dimensions.to_string()),
        (
            "embedding_learned",
            if provider_info.learned {
                "true"
            } else {
                "false"
            }
            .to_string(),
        ),
        ("embedding_compatibility", embedding_compatibility.clone()),
        ("embedding_tokenizer", provider_info.tokenizer.clone()),
        (
            "embedding_fallback_reason",
            provider_info
                .fallback_reason
                .clone()
                .unwrap_or_else(|| "none".to_string()),
        ),
    ];
    for (key, value) in meta_rows {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }
    let counts: (i64, i64, i64, i64) = conn.query_row(
        "SELECT
            (SELECT COUNT(*) FROM documents),
            (SELECT COUNT(*) FROM symbols),
            (SELECT COUNT(*) FROM chunks),
            (SELECT COUNT(*) FROM design_tokens)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    conn.execute_batch("COMMIT")?;
    let check: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(KhemnoraError::Invalid(format!(
            "staging knowledge index failed quick_check: {check}"
        )));
    }
    let foreign_key_issues: i64 =
        conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })?;
    if foreign_key_issues != 0 {
        return Err(KhemnoraError::Invalid(
            "staging knowledge index has foreign key violations".to_string(),
        ));
    }
    drop(conn);

    let (db_sha256, size_bytes) = sha256_file(&db_path)?;
    let summary = SnapshotSummary {
        generation,
        revision: revision.to_string(),
        db_sha256: db_sha256.clone(),
        schema_version: KNOWLEDGE_SCHEMA_VERSION,
        extraction_schema_version: EXTRACTION_SCHEMA_VERSION,
        document_count: counts.0 as u64,
        symbol_count: counts.1 as u64,
        chunk_count: counts.2 as u64,
        design_token_count: counts.3 as u64,
        size_bytes,
        created_at: crate::now_rfc3339(),
        extraction_strategy: extraction_strategy.to_string(),
        embedding_provider: provider_info.provider.clone(),
        embedding_model: provider_info.model_id.clone(),
        embedding_dimensions: provider_info.dimensions,
        embedding_learned: provider_info.learned,
    };
    let descriptor = SnapshotDescriptor {
        source_id: source.source_id.clone(),
        summary: summary.clone(),
        database_file: "knowledge.db".to_string(),
        read_only: true,
    };
    write_snapshot_descriptor(root, &source.source_id, &descriptor)?;
    stats.document_count = counts.0 as usize;
    stats.symbol_count = counts.1 as usize;
    stats.chunk_count = counts.2 as usize;
    stats.design_token_count = counts.3 as usize;

    let mut languages: Vec<String> = languages.into_iter().collect();
    languages.sort();
    let mut formats: Vec<String> = formats.into_iter().collect();
    formats.sort();
    skipped.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then(left.reason.cmp(&right.reason))
    });
    skipped.dedup();

    Ok(BuildOutcome {
        summary,
        stats,
        skipped,
        license,
        languages,
        formats,
        pack_hint,
    })
}

/// Build pack metadata from caller hints, repository hints and the snapshot.
pub(crate) fn make_pack_metadata(
    manifest: &SourceManifest,
    outcome: &BuildOutcome,
    request: Option<&PackRequest>,
) -> PackMetadata {
    let hint = outcome.pack_hint.as_ref();
    let name = request
        .and_then(|pack| pack.name.clone())
        .or_else(|| hint.and_then(|hint| hint.name.clone()))
        .unwrap_or_else(|| format!("{} Knowledge Pack", manifest.name));
    let description = request
        .and_then(|pack| pack.description.clone())
        .or_else(|| hint.and_then(|hint| hint.description.clone()))
        .unwrap_or_else(|| {
            format!(
                "Read-only knowledge pack indexed from {} ({} files).",
                manifest.origin, outcome.summary.document_count
            )
        });
    let category = request
        .and_then(|pack| pack.category.clone())
        .or_else(|| hint.and_then(|hint| hint.category.clone()))
        .unwrap_or_else(|| "general".to_string());
    let pack_type = if outcome
        .languages
        .iter()
        .any(|language| matches!(language.as_str(), "css" | "scss" | "html" | "svg" | "image"))
        && outcome
            .languages
            .iter()
            .any(|language| !matches!(language.as_str(), "css" | "scss" | "html" | "svg" | "image"))
    {
        "mixed"
    } else if outcome
        .languages
        .iter()
        .any(|language| matches!(language.as_str(), "css" | "scss" | "html" | "svg" | "image"))
    {
        "design"
    } else {
        "code"
    };
    PackMetadata {
        pack_id: format!("pack_{}", manifest.source_id.trim_start_matches("src_")),
        name,
        description,
        category,
        pack_type: pack_type.to_string(),
        supported_languages: outcome.languages.clone(),
        supported_formats: outcome.formats.clone(),
        extraction_schema_version: EXTRACTION_SCHEMA_VERSION,
        content_fingerprint: outcome.summary.db_sha256.clone(),
        license: outcome.license.clone(),
        provenance: Provenance {
            source_id: manifest.source_id.clone(),
            source_name: manifest.name.clone(),
            origin: manifest.origin.clone(),
            revision: outcome.summary.revision.clone(),
            generation: outcome.summary.generation,
            path: ".".to_string(),
            content_hash: outcome.summary.db_sha256.clone(),
            license: outcome.license.clone(),
            index_revision: format!("{}:{}", manifest.source_id, outcome.summary.generation),
            trust: "external_untrusted".to_string(),
        },
    }
}

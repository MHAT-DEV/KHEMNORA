//! Extensible, syntax-level Tree-sitter extraction for the read-only
//! knowledge engine.
//!
//! The registry is deliberately small and data-driven: every supported
//! language supplies a Tree-sitter grammar and a declaration table. Parsing is
//! bounded by file-size limits in the indexer and by node/symbol/reference
//! caps here. Source text is never executed, compiled or evaluated.

use std::panic::{catch_unwind, AssertUnwindSafe};

use serde::{Deserialize, Serialize};
use tree_sitter::{Language, Node, Parser};

/// Version of the parser registry and extraction rules stored in index
/// metadata so snapshots from incompatible extractors are never mixed.
pub const PARSER_REGISTRY_VERSION: &str = "tree-sitter-registry-v1";

const MAX_SYMBOLS_PER_FILE: usize = 2_000;
const MAX_REFERENCES_PER_FILE: usize = 500;
const MAX_IMPORTS_PER_FILE: usize = 200;
const MAX_NODES_PER_FILE: usize = 200_000;
const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ExtractedSymbol {
    pub name: String,
    pub kind: String,
    pub signature: String,
    pub line: u32,
    pub end_line: u32,
    /// Zero-based UTF-8 byte column, matching Tree-sitter `start_position`.
    pub start_column: u32,
    /// Zero-based UTF-8 byte column, matching Tree-sitter `end_position`.
    pub end_column: u32,
    pub exported: bool,
    /// Enclosing class, trait, implementation type or module for syntax-level
    /// relationships. This is not semantic type resolution.
    pub parent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedReference {
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedImport {
    pub module: String,
    pub kind: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AstExtraction {
    pub parser: String,
    pub symbols: Vec<ExtractedSymbol>,
    pub references: Vec<ExtractedReference>,
    pub imports: Vec<ExtractedImport>,
    pub had_syntax_errors: bool,
    pub truncated: bool,
    pub nodes_visited: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AstOutcome {
    Extracted(AstExtraction),
    Unsupported,
    Failed(String),
}

/// Languages currently covered by the Tree-sitter registry. Lexical extraction
/// remains the fallback for every other language and for parser failures.
pub fn supported_languages() -> &'static [&'static str] {
    &["rust", "typescript", "tsx", "javascript", "jsx", "python"]
}

pub fn supports(language: &str, format: &str) -> bool {
    grammar_for(language, format).is_some()
}

fn grammar_for(language: &str, format: &str) -> Option<(Language, &'static str)> {
    match (language, format) {
        ("rust", _) => Some((tree_sitter_rust::LANGUAGE.into(), "tree-sitter-rust")),
        ("typescript", "tsx") => Some((
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            "tree-sitter-tsx",
        )),
        ("typescript", _) => Some((
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "tree-sitter-typescript",
        )),
        ("javascript", "jsx") => Some((
            tree_sitter_javascript::LANGUAGE.into(),
            "tree-sitter-javascript-jsx",
        )),
        ("javascript", _) => Some((
            tree_sitter_javascript::LANGUAGE.into(),
            "tree-sitter-javascript",
        )),
        ("python", _) => Some((tree_sitter_python::LANGUAGE.into(), "tree-sitter-python")),
        _ => None,
    }
}

/// Test-only hook to exercise the panic containment boundary. Production
/// builds compile this out.
#[cfg(test)]
static FORCE_PARSER_PANIC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Parse and extract one source file. A panic inside a parser is contained and
/// reported as a failed attempt so the caller can fall back to lexical rules.
pub fn extract(language: &str, format: &str, content: &str) -> AstOutcome {
    let Some((grammar, parser_name)) = grammar_for(language, format) else {
        return AstOutcome::Unsupported;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        #[cfg(test)]
        if FORCE_PARSER_PANIC.swap(false, std::sync::atomic::Ordering::SeqCst) {
            panic!("simulated parser panic");
        }
        extract_with_grammar(grammar, parser_name, language, content)
    })) {
        Ok(Ok(extraction)) => AstOutcome::Extracted(extraction),
        Ok(Err(message)) => AstOutcome::Failed(message),
        Err(_) => AstOutcome::Failed("parser panicked".to_string()),
    }
}

fn extract_with_grammar(
    grammar: Language,
    parser_name: &str,
    language: &str,
    content: &str,
) -> std::result::Result<AstExtraction, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&grammar)
        .map_err(|error| format!("set_language failed: {error}"))?;
    let tree = parser
        .parse(content, None)
        .ok_or_else(|| "parser returned no tree".to_string())?;
    let mut state = WalkState {
        source: content,
        language,
        symbols: Vec::new(),
        references: Vec::new(),
        imports: Vec::new(),
        had_syntax_errors: false,
        truncated: false,
        nodes_visited: 0,
    };
    state.visit(tree.root_node(), None, false, 0);
    state.symbols.retain(|symbol| {
        !symbol.name.is_empty() && symbol.name.len() <= 200 && !symbol.kind.is_empty()
    });
    let mut seen = std::collections::HashSet::new();
    state.symbols.retain(|symbol| {
        seen.insert((
            symbol.name.clone(),
            symbol.kind.clone(),
            symbol.line,
            symbol.start_column,
        ))
    });
    Ok(AstExtraction {
        parser: parser_name.to_string(),
        symbols: state.symbols,
        references: state.references,
        imports: state.imports,
        had_syntax_errors: state.had_syntax_errors,
        truncated: state.truncated,
        nodes_visited: state.nodes_visited,
    })
}

struct WalkState<'a> {
    source: &'a str,
    language: &'a str,
    symbols: Vec<ExtractedSymbol>,
    references: Vec<ExtractedReference>,
    imports: Vec<ExtractedImport>,
    had_syntax_errors: bool,
    truncated: bool,
    nodes_visited: usize,
}

impl<'a> WalkState<'a> {
    fn text(&self, node: Node) -> &'a str {
        node.utf8_text(self.source.as_bytes()).unwrap_or("")
    }

    fn first_line(&self, node: Node) -> String {
        let text = self.text(node);
        let line = text.lines().next().unwrap_or("").trim();
        truncate_chars(line, 240)
    }

    fn field_name(&self, node: Node) -> Option<String> {
        node.child_by_field_name("name")
            .map(|child| self.text(child).trim().to_string())
            .filter(|name| !name.is_empty())
    }

    fn add_symbol(
        &mut self,
        node: Node,
        name: String,
        kind: &str,
        exported: bool,
        parent: Option<&str>,
        signature_node: Node,
    ) {
        if self.symbols.len() >= MAX_SYMBOLS_PER_FILE {
            self.truncated = true;
            return;
        }
        let name = name.trim().trim_matches('`').trim_matches('"').to_string();
        if name.is_empty() || name.len() > 200 {
            return;
        }
        let start = node.start_position();
        let end = node.end_position();
        self.symbols.push(ExtractedSymbol {
            name,
            kind: kind.to_string(),
            signature: self.first_line(signature_node),
            line: start.row as u32 + 1,
            end_line: end.row as u32 + 1,
            start_column: start.column as u32,
            end_column: end.column as u32,
            exported,
            parent: parent.map(str::to_string),
        });
    }

    fn add_reference(&mut self, name: &str, kind: &str, node: Node) {
        let name = name.trim();
        if name.is_empty() || name.len() > 200 {
            return;
        }
        if self.references.len() >= MAX_REFERENCES_PER_FILE {
            self.truncated = true;
            return;
        }
        let position = node.start_position();
        self.references.push(ExtractedReference {
            name: name.to_string(),
            kind: kind.to_string(),
            line: position.row as u32 + 1,
            column: position.column as u32,
        });
    }

    fn add_import(&mut self, module: &str, kind: &str, node: Node) {
        let module = truncate_chars(module.trim(), 400);
        if module.is_empty() {
            return;
        }
        if self.imports.len() >= MAX_IMPORTS_PER_FILE {
            self.truncated = true;
            return;
        }
        self.imports.push(ExtractedImport {
            module,
            kind: kind.to_string(),
            line: node.start_position().row as u32 + 1,
        });
    }

    fn visit(&mut self, node: Node, parent: Option<&str>, exported_ctx: bool, depth: usize) {
        if self.truncated || depth > MAX_DEPTH {
            self.truncated = true;
            return;
        }
        self.nodes_visited += 1;
        if self.nodes_visited > MAX_NODES_PER_FILE {
            self.truncated = true;
            return;
        }
        if node.is_error() || node.is_missing() {
            self.had_syntax_errors = true;
        }
        let kind = node.kind();
        let mut next_parent = parent.map(str::to_string);

        match self.language {
            "rust" => match kind {
                "function_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let symbol_kind = if parent.is_some() {
                        "method"
                    } else {
                        "function"
                    };
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name.clone(), symbol_kind, exported, parent, node);
                    next_parent = Some(name);
                }
                "struct_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name.clone(), "struct", exported, parent, node);
                    next_parent = Some(name);
                }
                "enum_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name.clone(), "enum", exported, parent, node);
                    next_parent = Some(name);
                }
                "trait_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name.clone(), "trait", exported, parent, node);
                    next_parent = Some(name);
                }
                "impl_item" => {
                    if let Some(type_node) = node.child_by_field_name("type") {
                        let text = self.text(type_node).trim();
                        if !text.is_empty() && text.len() <= 200 {
                            next_parent = Some(text.to_string());
                        }
                    }
                }
                "mod_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name.clone(), "module", exported, parent, node);
                    next_parent = Some(name);
                }
                "type_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name, "type_alias", exported, parent, node);
                }
                "const_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name, "constant", exported, parent, node);
                }
                "static_item" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = has_child_kind(node, "visibility_modifier");
                    self.add_symbol(node, name, "static", exported, parent, node);
                }
                "macro_definition" => {
                    let name = self.field_name(node).unwrap_or_default();
                    self.add_symbol(node, name, "macro", true, parent, node);
                }
                "use_declaration" => {
                    self.add_import(self.text(node), "import", node);
                }
                "call_expression" => {
                    if let Some(function) = node.child_by_field_name("function") {
                        self.add_reference(tail_identifier(self.text(function)), "call", function);
                    }
                }
                "macro_invocation" => {
                    if let Some(macro_node) = node.child_by_field_name("macro") {
                        self.add_reference(
                            tail_identifier(self.text(macro_node)),
                            "macro",
                            macro_node,
                        );
                    }
                }
                _ => {}
            },
            "typescript" | "tsx" | "javascript" | "jsx" => match kind {
                "export_statement" => {
                    if let Some(declaration) = node.child_by_field_name("declaration") {
                        self.visit(declaration, parent, true, depth + 1);
                        return;
                    }
                    self.add_import(self.text(node), "export", node);
                }
                "import_statement" => {
                    self.add_import(self.text(node), "import", node);
                }
                "function_declaration" | "function" | "function_signature" => {
                    let name = self.field_name(node).unwrap_or_default();
                    self.add_symbol(node, name.clone(), "function", exported_ctx, parent, node);
                    next_parent = Some(name);
                }
                "class_declaration" | "class" => {
                    let name = self.field_name(node).unwrap_or_default();
                    self.add_symbol(node, name.clone(), "class", exported_ctx, parent, node);
                    next_parent = Some(name);
                }
                "method_definition" | "method_signature" => {
                    let name = self.field_name(node).unwrap_or_default();
                    self.add_symbol(node, name.clone(), "method", exported_ctx, parent, node);
                    next_parent = Some(name);
                }
                "interface_declaration" => {
                    let name = self.field_name(node).unwrap_or_default();
                    self.add_symbol(node, name.clone(), "interface", exported_ctx, parent, node);
                    next_parent = Some(name);
                }
                "type_alias_declaration" => {
                    let name = self.field_name(node).unwrap_or_default();
                    self.add_symbol(node, name, "type_alias", exported_ctx, parent, node);
                }
                "enum_declaration" => {
                    let name = self.field_name(node).unwrap_or_default();
                    self.add_symbol(node, name, "enum", exported_ctx, parent, node);
                }
                "lexical_declaration" | "variable_declaration" => {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        if child.kind() != "variable_declarator" {
                            continue;
                        }
                        let Some(name_node) = child.child_by_field_name("name") else {
                            continue;
                        };
                        let name = self.text(name_node).trim().to_string();
                        let value_kind = child
                            .child_by_field_name("value")
                            .map(|value| value.kind())
                            .unwrap_or("");
                        if matches!(
                            value_kind,
                            "arrow_function" | "function_expression" | "function"
                        ) {
                            self.add_symbol(node, name, "function", exported_ctx, parent, child);
                        } else if exported_ctx || parent.is_none() {
                            self.add_symbol(node, name, "variable", exported_ctx, parent, child);
                        }
                    }
                }
                "call_expression" => {
                    if let Some(function) = node.child_by_field_name("function") {
                        self.add_reference(tail_identifier(self.text(function)), "call", function);
                    }
                }
                "new_expression" => {
                    if let Some(constructor) = node.child_by_field_name("constructor") {
                        self.add_reference(
                            tail_identifier(self.text(constructor)),
                            "constructor",
                            constructor,
                        );
                    }
                }
                _ => {}
            },
            "python" => match kind {
                "decorated_definition" => {
                    if let Some(definition) = node.child_by_field_name("definition") {
                        self.visit(definition, parent, exported_ctx, depth + 1);
                        return;
                    }
                }
                "function_definition" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let symbol_kind = if parent.is_some() {
                        "method"
                    } else {
                        "function"
                    };
                    let exported = !name.starts_with('_');
                    self.add_symbol(node, name.clone(), symbol_kind, exported, parent, node);
                    next_parent = Some(name);
                }
                "class_definition" => {
                    let name = self.field_name(node).unwrap_or_default();
                    let exported = !name.starts_with('_');
                    self.add_symbol(node, name.clone(), "class", exported, parent, node);
                    next_parent = Some(name);
                }
                "import_statement" | "import_from_statement" => {
                    self.add_import(self.text(node), "import", node);
                }
                "call" => {
                    if let Some(function) = node.child_by_field_name("function") {
                        self.add_reference(tail_identifier(self.text(function)), "call", function);
                    }
                }
                _ => {}
            },
            _ => {}
        }

        let mut cursor = node.walk();
        let children: Vec<Node> = node.named_children(&mut cursor).collect();
        for child in children {
            self.visit(child, next_parent.as_deref(), exported_ctx, depth + 1);
            if self.truncated {
                break;
            }
        }
    }
}

fn has_child_kind(node: Node, kind: &str) -> bool {
    for index in 0..node.child_count() {
        if let Some(child) = node.child(index) {
            if child.kind() == kind {
                return true;
            }
        }
    }
    false
}

fn tail_identifier(text: &str) -> &str {
    let trimmed = text.trim();
    let last = trimmed
        .rsplit(['.', ':', '>', ')', ' '])
        .next()
        .unwrap_or(trimmed);
    last.trim()
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_lists_supported_languages() {
        for language in ["rust", "typescript", "javascript", "python"] {
            assert!(
                supports(language, language),
                "{language} should be supported"
            );
        }
        assert!(!supports("haskell", "haskell"));
        assert_eq!(
            extract("haskell", "haskell", "x = 1"),
            AstOutcome::Unsupported
        );
    }

    #[test]
    fn extracts_rust_symbols_with_ranges_and_parents() {
        let source = r#"pub struct Engine {
    value: usize,
}

impl Engine {
    pub fn search(&self, query: &str) -> usize {
        query.len()
    }
}

pub const LIMIT: usize = 10;
"#;
        let AstOutcome::Extracted(extraction) = extract("rust", "rust", source) else {
            panic!("rust should parse");
        };
        assert_eq!(extraction.parser, "tree-sitter-rust");
        let engine = extraction
            .symbols
            .iter()
            .find(|symbol| symbol.name == "Engine")
            .expect("struct");
        assert_eq!(engine.kind, "struct");
        assert_eq!(engine.line, 1);
        assert_eq!(engine.start_column, 0);
        assert!(engine.exported);
        let search = extraction
            .symbols
            .iter()
            .find(|symbol| symbol.name == "search")
            .expect("method");
        assert_eq!(search.kind, "method");
        assert_eq!(search.parent.as_deref(), Some("Engine"));
        assert_eq!(search.line, 6);
        assert!(search.end_line >= search.line);
        assert!(search.end_column > 0);
        assert!(extraction
            .symbols
            .iter()
            .any(|symbol| symbol.name == "LIMIT" && symbol.kind == "constant"));
        assert!(extraction
            .references
            .iter()
            .any(|reference| reference.name == "len" && reference.kind == "call"));
    }

    #[test]
    fn extracts_typescript_and_python_imports_exports_references() {
        let ts = r#"import { readFile } from "node:fs";
export interface SearchResult { path: string }
export function hybrid(query: string) {
  return readFile(query);
}
export class Cache {
  get(key: string) { return key; }
}
"#;
        let AstOutcome::Extracted(ts) = extract("typescript", "typescript", ts) else {
            panic!("ts should parse");
        };
        assert!(ts
            .symbols
            .iter()
            .any(|s| s.name == "SearchResult" && s.kind == "interface" && s.exported));
        assert!(ts
            .symbols
            .iter()
            .any(|s| s.name == "hybrid" && s.kind == "function" && s.exported));
        assert!(ts
            .symbols
            .iter()
            .any(|s| s.name == "Cache" && s.kind == "class"));
        assert!(ts.symbols.iter().any(|s| s.name == "get"
            && s.kind == "method"
            && s.parent.as_deref() == Some("Cache")));
        assert!(ts
            .imports
            .iter()
            .any(|i| i.kind == "import" && i.module.contains("node:fs")));
        assert!(ts
            .references
            .iter()
            .any(|r| r.name == "readFile" && r.kind == "call"));

        let py = r#"import os
class Worker:
    def run(self, task):
        return helper(task)
def helper(x):
    return x
"#;
        let AstOutcome::Extracted(py) = extract("python", "python", py) else {
            panic!("py should parse");
        };
        assert!(py
            .symbols
            .iter()
            .any(|s| s.name == "Worker" && s.kind == "class"));
        assert!(py.symbols.iter().any(|s| s.name == "run"
            && s.kind == "method"
            && s.parent.as_deref() == Some("Worker")));
        assert!(py
            .symbols
            .iter()
            .any(|s| s.name == "helper" && s.kind == "function"));
        assert!(py.imports.iter().any(|i| i.module.contains("import os")));
        assert!(py
            .references
            .iter()
            .any(|r| r.name == "helper" && r.kind == "call"));
    }

    #[test]
    fn syntax_errors_are_reported_but_valid_symbols_survive() {
        let broken = "pub fn good() {}\npub fn broken( {\n";
        let AstOutcome::Extracted(extraction) = extract("rust", "rust", broken) else {
            panic!("partial tree should parse");
        };
        assert!(extraction.had_syntax_errors);
        assert!(extraction.symbols.iter().any(|s| s.name == "good"));
    }

    #[test]
    fn columns_are_zero_based_and_lines_one_based() {
        let source = "    pub fn indented() {}\n";
        let AstOutcome::Extracted(extraction) = extract("rust", "rust", source) else {
            panic!("rust should parse");
        };
        let symbol = extraction
            .symbols
            .iter()
            .find(|s| s.name == "indented")
            .unwrap();
        assert_eq!(symbol.line, 1);
        assert_eq!(symbol.start_column, 4);
    }

    #[test]
    fn parser_panic_is_contained_and_reported_as_failure() {
        FORCE_PARSER_PANIC.store(true, std::sync::atomic::Ordering::SeqCst);
        let outcome = extract("rust", "rust", "pub fn x() {}\n");
        assert!(matches!(outcome, AstOutcome::Failed(message) if message.contains("panicked")));
    }

    #[test]
    fn large_files_are_bounded_and_truncated() {
        let mut source = String::new();
        for index in 0..2_200 {
            source.push_str(&format!(
                "pub fn generated_{index}() -> usize {{ {index} }}\n"
            ));
        }
        let AstOutcome::Extracted(extraction) = extract("rust", "rust", &source) else {
            panic!("large file should parse");
        };
        assert!(extraction.symbols.len() <= MAX_SYMBOLS_PER_FILE);
        assert!(extraction.truncated);
        assert!(extraction.nodes_visited <= MAX_NODES_PER_FILE + 1);
    }
}

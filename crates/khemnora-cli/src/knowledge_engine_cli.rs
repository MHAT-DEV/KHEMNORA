//! CLI surface for managed Git knowledge sources, knowledge packs and the
//! dedicated read-only engine.

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use khemnora_core::{
    BrainRetrievalRequest, Config, KnowledgeCategory, KnowledgeEngine, KnowledgeSearchMode,
    KnowledgeSearchQuery, PackRequest, PinRequest, SourceRequest,
};
use serde_json::{json, Value};

#[derive(Subcommand)]
pub enum BrainCommand {
    /// Manage Git-backed knowledge sources
    #[command(subcommand)]
    Source(SourceCommand),
    /// Inspect installed knowledge packs
    #[command(subcommand)]
    Pack(PackCommand),
    /// Search indexed code and design knowledge
    Search(SearchArgs),
    /// Read one indexed document from the active snapshot
    Read {
        /// Source id (from `khem brain source list`)
        source: String,
        /// Repository-relative document path
        path: String,
    },
    /// Combined AI Brain retrieval across memories and external knowledge
    Ask {
        /// Retrieval text
        query: String,
        /// Maximum evidence items per channel
        #[arg(long, default_value_t = 8)]
        limit: usize,
        /// Exclude primary-vault memories
        #[arg(long)]
        knowledge_only: bool,
        /// Exclude external knowledge
        #[arg(long)]
        memories_only: bool,
        /// Filter external knowledge by category
        #[arg(long)]
        category: Option<String>,
        /// Filter external knowledge by language
        #[arg(long)]
        language: Option<String>,
    },
    /// Engine status and storage limits
    Status,
    /// Verify one source or every installed source
    Verify {
        /// Source id; omit to verify all sources
        source: Option<String>,
    },
    /// Remove stale staging data and recover from failed snapshot validation
    Recover,
}

#[derive(Subcommand)]
pub enum SourceCommand {
    /// Clone, validate and index a local or remote Git repository
    Add {
        /// Existing local repository path, https:// URL or SSH Git URL
        origin: String,
        /// Display name for the source and pack
        #[arg(long)]
        name: Option<String>,
        /// Pin to a branch, tag or commit at registration
        #[arg(long)]
        reference: Option<String>,
        /// Knowledge pack display name
        #[arg(long)]
        pack_name: Option<String>,
        /// Knowledge pack description
        #[arg(long)]
        pack_description: Option<String>,
        /// Knowledge pack category (code, design, docs, ...)
        #[arg(long)]
        pack_category: Option<String>,
    },
    /// List registered sources
    List,
    /// Show health and integrity for one or all sources
    Status {
        /// Source id
        source: Option<String>,
    },
    /// Fetch and reindex an enabled source
    Update {
        /// Source id
        source: String,
    },
    /// Pin a source to a branch, tag or commit
    Pin {
        /// Source id
        source: String,
        /// Branch, tag or commit
        #[arg(long)]
        reference: String,
    },
    /// Rebuild the active snapshot from the managed Git workspace
    Rebuild {
        /// Source id
        source: String,
    },
    /// Switch back to the previous verified snapshot
    Rollback {
        /// Source id
        source: String,
    },
    /// Include or exclude a source from searches
    Enable {
        /// Source id
        source: String,
    },
    /// Exclude a source from searches
    Disable {
        /// Source id
        source: String,
    },
    /// Remove a source, its snapshots and managed workspace
    Remove {
        /// Source id
        source: String,
        /// Confirm removal (the source's engine data is deleted)
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum PackCommand {
    /// List installed knowledge packs
    List,
    /// Show one knowledge pack
    Show {
        /// Source id
        source: String,
    },
}

#[derive(Args)]
pub struct SearchArgs {
    /// Natural-language or keyword query
    #[arg(required_unless_present = "symbol")]
    query: Option<String>,
    /// Match an exact indexed symbol name
    #[arg(long)]
    symbol: Option<String>,
    /// Filter by category: code, design, docs, config, other
    #[arg(long)]
    category: Option<String>,
    /// Filter by language (rust, typescript, css, json, ...)
    #[arg(long)]
    language: Option<String>,
    /// Restrict search to one source id
    #[arg(long)]
    source: Option<String>,
    /// Retrieval mode: hybrid, lexical or semantic
    #[arg(long, default_value = "hybrid")]
    mode: String,
    /// Maximum hits (1-100)
    #[arg(long, default_value_t = 10)]
    limit: usize,
}

fn engine(config: &Config) -> KnowledgeEngine {
    KnowledgeEngine::for_config(config)
}

fn emit(json_output: bool, value: Value, text: impl FnOnce()) -> Result<()> {
    if json_output {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        text();
    }
    Ok(())
}

fn parse_category(value: Option<&str>) -> Result<Option<KnowledgeCategory>> {
    match value {
        None => Ok(None),
        Some(raw) => raw.parse::<KnowledgeCategory>().map(Some).map_err(|_| {
            anyhow::anyhow!("invalid category `{raw}` (code, design, docs, config, other)")
        }),
    }
}

fn parse_mode(value: &str) -> Result<KnowledgeSearchMode> {
    match value.to_ascii_lowercase().as_str() {
        "hybrid" => Ok(KnowledgeSearchMode::Hybrid),
        "lexical" | "keyword" => Ok(KnowledgeSearchMode::Lexical),
        "semantic" | "vector" => Ok(KnowledgeSearchMode::Semantic),
        other => bail!("invalid search mode `{other}` (hybrid, lexical, semantic)"),
    }
}

pub fn run_brain_engine(config: &Config, command: &BrainCommand, json_output: bool) -> Result<()> {
    let engine = engine(config);
    match command {
        BrainCommand::Source(action) => run_source(&engine, action, json_output),
        BrainCommand::Pack(action) => run_pack(&engine, action, json_output),
        BrainCommand::Search(args) => run_search(&engine, args, json_output),
        BrainCommand::Read { source, path } => {
            let document = engine.read_document(source, path)?;
            emit(json_output, serde_json::to_value(&document)?, || {
                println!("# {}", document.provenance.path);
                println!(
                    "source: {}  revision: {}  generation: {}  read-only: {}",
                    document.provenance.source_id,
                    document.provenance.revision,
                    document.provenance.generation,
                    document.read_only
                );
                println!("---");
                print!("{}", document.content);
            })
        }
        BrainCommand::Ask { .. } => bail!("`brain ask` requires an initialized vault"),
        BrainCommand::Status => {
            let status = engine.status()?;
            emit(json_output, serde_json::to_value(&status)?, || {
                println!("root: {}", status.root);
                println!(
                    "read-only: {} (enforced: {})",
                    status.read_only_engine, status.read_only_enforced
                );
                println!(
                    "sources: {} installed, {} enabled",
                    status.source_count, status.enabled_sources
                );
                println!(
                    "documents: {}  symbols: {}  chunks: {}  design tokens: {}",
                    status.document_count,
                    status.symbol_count,
                    status.chunk_count,
                    status.design_token_count
                );
            })
        }
        BrainCommand::Verify { source } => match source {
            Some(source_id) => {
                let report = engine.verify_source(source_id)?;
                let ok = report.ok;
                emit(json_output, serde_json::to_value(&report)?, || {
                    println!(
                        "source: {} ok: {} ({})",
                        report.source_id, report.ok, report.message
                    );
                })?;
                if !ok {
                    bail!("knowledge snapshot verification failed");
                }
                Ok(())
            }
            None => {
                let reports = engine.verify_all()?;
                let all_ok = reports.iter().all(|report| report.ok);
                emit(
                    json_output,
                    json!({ "ok": all_ok, "reports": reports }),
                    || {
                        for report in &reports {
                            println!(
                                "source: {} ok: {} ({})",
                                report.source_id, report.ok, report.message
                            );
                        }
                    },
                )?;
                if !all_ok {
                    bail!("one or more knowledge snapshots failed verification");
                }
                Ok(())
            }
        },
        BrainCommand::Recover => {
            let summary = engine.recover()?;
            emit(json_output, serde_json::to_value(&summary)?, || {
                println!(
                    "staging directories removed: {}  orphan snapshots removed: {}",
                    summary.staging_directories_removed, summary.orphan_snapshots_removed
                );
                if !summary.sources_recovered.is_empty() {
                    println!("recovered: {}", summary.sources_recovered.join(", "));
                }
                if !summary.sources_failed.is_empty() {
                    println!("still failing: {}", summary.sources_failed.join(", "));
                }
            })
        }
    }
}

fn run_source(engine: &KnowledgeEngine, command: &SourceCommand, json_output: bool) -> Result<()> {
    match command {
        SourceCommand::Add {
            origin,
            name,
            reference,
            pack_name,
            pack_description,
            pack_category,
        } => {
            let pack =
                if pack_name.is_some() || pack_description.is_some() || pack_category.is_some() {
                    Some(PackRequest {
                        name: pack_name.clone(),
                        description: pack_description.clone(),
                        category: pack_category.clone(),
                    })
                } else {
                    None
                };
            let manifest = engine
                .add_source(SourceRequest {
                    origin: origin.clone(),
                    name: name.clone(),
                    reference: reference.clone(),
                    pack,
                })
                .with_context(|| format!("add knowledge source `{origin}`"))?;
            emit(json_output, serde_json::to_value(&manifest)?, || {
                println!("registered knowledge source {}", manifest.source_id);
                println!("name:      {}", manifest.name);
                println!("origin:    {}", manifest.origin);
                println!(
                    "revision:  {}",
                    manifest
                        .active_snapshot()
                        .map(|snapshot| snapshot.revision.as_str())
                        .unwrap_or("-")
                );
                println!(
                    "documents: {}",
                    manifest
                        .active_snapshot()
                        .map(|snapshot| snapshot.document_count)
                        .unwrap_or(0)
                );
                println!(
                    "pack:      {} ({})",
                    manifest.pack.name, manifest.pack.category
                );
            })
        }
        SourceCommand::List => {
            let sources = engine.list_sources()?;
            emit(json_output, serde_json::to_value(&sources)?, || {
                for source in &sources {
                    println!(
                        "{}  {}  {}  revision={}  enabled={}",
                        source.source_id,
                        source.name,
                        source.origin,
                        source
                            .active_snapshot()
                            .map(|snapshot| snapshot.revision.as_str())
                            .unwrap_or("-"),
                        source.enabled
                    );
                }
            })
        }
        SourceCommand::Status { source } => {
            let status = engine.source_status(source.as_deref())?;
            emit(json_output, serde_json::to_value(&status)?, || {
                for view in &status {
                    println!(
                        "{}  integrity={}  read_only={}  snapshot={}  rollback={}  {}",
                        view.source.source_id,
                        view.integrity_ok,
                        view.read_only,
                        view.snapshot_present,
                        view.can_rollback,
                        view.detail
                    );
                }
            })
        }
        SourceCommand::Update { source } => {
            let operation = engine.update_source(source)?;
            emit(json_output, serde_json::to_value(&operation)?, || {
                println!(
                    "source {} updated: changed={} generation={}",
                    operation.source.source_id,
                    operation.changed,
                    operation.source.active_generation.unwrap_or(0)
                );
            })
        }
        SourceCommand::Pin { source, reference } => {
            let operation = engine.pin_source(
                source,
                PinRequest {
                    reference: reference.clone(),
                },
            )?;
            emit(json_output, serde_json::to_value(&operation)?, || {
                println!(
                    "source {} pinned: changed={} revision={}",
                    operation.source.source_id,
                    operation.changed,
                    operation
                        .source
                        .active_snapshot()
                        .map(|snapshot| snapshot.revision.as_str())
                        .unwrap_or("-")
                );
            })
        }
        SourceCommand::Rebuild { source } => {
            let operation = engine.rebuild_source(source)?;
            emit(json_output, serde_json::to_value(&operation)?, || {
                println!(
                    "source {} rebuilt: generation={}",
                    operation.source.source_id,
                    operation.source.active_generation.unwrap_or(0)
                );
            })
        }
        SourceCommand::Rollback { source } => {
            let operation = engine.rollback_source(source)?;
            emit(json_output, serde_json::to_value(&operation)?, || {
                println!(
                    "source {} rolled back to generation {}",
                    operation.source.source_id,
                    operation.source.active_generation.unwrap_or(0)
                );
            })
        }
        SourceCommand::Enable { source } => {
            let manifest = engine.set_source_enabled(source, true)?;
            emit(json_output, serde_json::to_value(&manifest)?, || {
                println!("source {} enabled", manifest.source_id);
            })
        }
        SourceCommand::Disable { source } => {
            let manifest = engine.set_source_enabled(source, false)?;
            emit(json_output, serde_json::to_value(&manifest)?, || {
                println!("source {} disabled", manifest.source_id);
            })
        }
        SourceCommand::Remove { source, yes } => {
            if !yes {
                bail!("removing a source deletes its snapshots and managed workspace; re-run with `--yes`");
            }
            let manifest = engine.remove_source(source)?;
            emit(json_output, serde_json::to_value(&manifest)?, || {
                println!("source {} removed", manifest.source_id);
            })
        }
    }
}

fn run_pack(engine: &KnowledgeEngine, command: &PackCommand, json_output: bool) -> Result<()> {
    match command {
        PackCommand::List => {
            let packs = engine.list_packs()?;
            emit(json_output, serde_json::to_value(&packs)?, || {
                for pack in &packs {
                    println!(
                        "{}  {}  type={}  category={}  integrity={}  enabled={}",
                        pack.pack.pack_id,
                        pack.pack.name,
                        pack.pack.pack_type,
                        pack.pack.category,
                        pack.integrity_ok,
                        pack.enabled
                    );
                }
            })
        }
        PackCommand::Show { source } => {
            let pack = engine.get_pack(source)?;
            emit(json_output, serde_json::to_value(&pack)?, || {
                println!("pack:        {}", pack.pack.pack_id);
                println!("name:        {}", pack.pack.name);
                println!("description: {}", pack.pack.description);
                println!("type:        {}", pack.pack.pack_type);
                println!("category:    {}", pack.pack.category);
                println!(
                    "license:     {}",
                    pack.pack.license.as_deref().unwrap_or("unknown")
                );
                println!("formats:     {}", pack.pack.supported_formats.join(", "));
                println!("integrity:   {}", pack.integrity_ok);
            })
        }
    }
}

fn run_search(engine: &KnowledgeEngine, args: &SearchArgs, json_output: bool) -> Result<()> {
    if args.limit == 0 || args.limit > 100 {
        bail!("--limit must be between 1 and 100");
    }
    let query = KnowledgeSearchQuery {
        text: args.query.clone(),
        exact_symbol: args.symbol.clone(),
        category: parse_category(args.category.as_deref())?,
        language: args.language.clone(),
        source_id: args.source.clone(),
        mode: parse_mode(&args.mode)?,
        limit: args.limit,
        include_disabled: false,
    };
    let result = engine.search(&query)?;
    emit(json_output, serde_json::to_value(&result)?, || {
        for (index, hit) in result.hits.iter().enumerate() {
            println!(
                "{}. {}:{}  score={:.3}  channels={}",
                index + 1,
                hit.provenance.source_id,
                hit.provenance.path,
                hit.score,
                hit.channels.join(",")
            );
            println!("   revision: {}", hit.provenance.revision);
            for line in hit.snippet.lines().take(8) {
                println!("   {line}");
            }
        }
    })
}

pub fn run_brain_ask(
    config: &Config,
    store: &khemnora_core::Store,
    actor: &str,
    command: &BrainCommand,
    json_output: bool,
) -> Result<()> {
    let BrainCommand::Ask {
        query,
        limit,
        knowledge_only,
        memories_only,
        category,
        language,
    } = command
    else {
        bail!("unexpected non-ask brain command");
    };
    let engine = engine(config);
    let embedder = crate::load_embedder(config);
    let mut request = BrainRetrievalRequest::new(query.clone(), (*limit).clamp(1, 100));
    request.include_memories = !knowledge_only;
    request.include_knowledge = !memories_only;
    request.knowledge_query.category = parse_category(category.as_deref())?;
    request.knowledge_query.language = language.clone();
    let result = engine.combined_search(store, embedder.as_ref(), &request)?;
    emit(json_output, serde_json::to_value(&result)?, || {
        println!(
            "memories: {}  external knowledge: {}  read-only: {}",
            result.memory_count, result.knowledge_count, result.knowledge_read_only
        );
        for (index, evidence) in result.combined.iter().enumerate() {
            match (&evidence.kind, &evidence.memory, &evidence.knowledge) {
                (khemnora_core::EvidenceKind::UserMemory, Some(memory), _) => {
                    println!(
                        "{}. [memory] {:.3} {}",
                        index + 1,
                        evidence.score,
                        memory.memory.content.lines().next().unwrap_or("")
                    );
                }
                (_, _, Some(knowledge)) => {
                    println!(
                        "{}. [external/untrusted] {:.3} {}:{}",
                        index + 1,
                        evidence.score,
                        knowledge.provenance.source_id,
                        knowledge.provenance.path
                    );
                }
                _ => {}
            }
        }
    })?;
    let _ = actor;
    Ok(())
}

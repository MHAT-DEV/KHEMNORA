use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use khemnora_core::{
    analyze_contradictions, consolidate_memories, extract_memories, provider_from_config,
    suggest_relationships, summarize_memory, Config, ContextProfile, ContextRequest, Entity,
    EvaluationCase, HandoffRequest, HashingEmbedder, HeuristicTokenizer, Memory, MemoryFilter,
    MemoryKind, MemoryPatch, NewDocument, NewEntity, NewMemory, NewRelationship, RetrievalQuery,
    Store, VerificationStatus,
};

#[derive(Parser)]
#[command(
    name = "khem",
    version,
    about = "KHEMNORA - AI Memory & Knowledge OS",
    long_about = "Local-first memory and knowledge storage for humans and AI agents."
)]
struct Cli {
    /// Vault directory (default: %APPDATA%\KHEMNORA or $KHEMNORA_VAULT)
    #[arg(long, global = true)]
    vault: Option<PathBuf>,

    /// Machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create the vault directory, config and database
    Init,
    /// Show resolved configuration
    Config,
    /// Vault statistics
    Stats,
    /// Write a consistent database snapshot
    Backup {
        /// Destination file; must not already exist
        #[arg(long)]
        to: PathBuf,
    },
    /// Restore a verified backup, preserving the vault it replaces
    Restore {
        /// Backup file to restore
        #[arg(long)]
        from: PathBuf,
        /// Confirm replacing the vault (the previous vault is kept next to it)
        #[arg(long)]
        yes: bool,
    },
    /// Show the audit log
    Audit {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Refresh derived search indexes (FTS5 + local embeddings)
    Index {
        /// Drop and rebuild all derived index data
        #[arg(long)]
        rebuild: bool,
    },
    /// Hybrid search: FTS5/BM25, vectors, filters, cues and graph expansion
    Search {
        query: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        verification: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        entity: Option<String>,
        #[arg(long)]
        cue: Option<String>,
        /// Keep memories valid at this RFC 3339 instant
        #[arg(long)]
        valid_at: Option<String>,
        #[arg(long)]
        include_archived: bool,
        /// Expand through entities of the top hits
        #[arg(long)]
        graph: bool,
        /// Expand only when the first pass returns too few hits
        #[arg(long)]
        adaptive: bool,
        /// Attach evidence sources
        #[arg(long)]
        sources: bool,
        /// Weight results by provenance, confidence and importance
        #[arg(long)]
        rerank: bool,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long, default_value_t = 200)]
        candidates: usize,
    },
    /// Assemble a compact, budgeted context for a task
    Context {
        task: String,
        /// Retrieval text (defaults to the task)
        #[arg(long)]
        query: Option<String>,
        /// minimal, balanced or comprehensive
        #[arg(long, default_value = "balanced")]
        profile: String,
        #[arg(long)]
        budget: Option<usize>,
        #[arg(long)]
        max_memories: Option<usize>,
        /// Attach evidence sources
        #[arg(long)]
        sources: bool,
        /// Disable the progressive second retrieval pass
        #[arg(long)]
        no_progressive: bool,
        /// Disable provenance reranking
        #[arg(long)]
        no_rerank: bool,
    },
    /// Build a compact handoff brief for another agent
    Handoff {
        task: String,
        /// Retrieval text (defaults to the task)
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value_t = 1200)]
        budget: usize,
        #[arg(long, default_value_t = 20)]
        max_items: usize,
    },
    /// Compare full-history, selective and hybrid context strategies
    Evaluate {
        task: String,
        /// Ground-truth relevant memory id (repeatable)
        #[arg(long = "relevant", required = true)]
        relevant: Vec<String>,
        #[arg(long, default_value_t = 2000)]
        budget: usize,
    },
    /// Run the MCP server on stdio
    Mcp,
    /// Optional AI-assisted knowledge services
    #[command(subcommand)]
    Ai(AiCommand),
    /// Source documents
    #[command(subcommand)]
    Doc(DocCommand),
    /// Memory records
    #[command(subcommand)]
    Mem(MemCommand),
    /// Entities
    #[command(subcommand)]
    Entity(EntityCommand),
    /// Typed relationships
    #[command(subcommand)]
    Rel(RelCommand),
    /// Knowledge graph
    #[command(subcommand)]
    Graph(GraphCommand),
    /// Inspect, diagnose and restore the vault without the normal app
    #[command(subcommand)]
    Recovery(RecoveryCommand),
}

#[derive(Subcommand)]
enum DocCommand {
    /// Store a source document
    Add {
        #[arg(long)]
        title: String,
        /// Inline document content
        #[arg(long, conflicts_with = "content_file")]
        content: Option<String>,
        /// Read document content from a UTF-8 file
        #[arg(long, value_name = "PATH")]
        content_file: Option<PathBuf>,
        /// Where the document came from (path, URL, ...)
        #[arg(long)]
        origin: Option<String>,
        #[arg(long, default_value = "text/plain")]
        media_type: String,
    },
    /// Read a document
    Get { id: String },
    /// List documents
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Permanently delete a document
    Delete {
        id: String,
        /// Confirm irreversible deletion
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum MemCommand {
    /// Create a memory
    Add {
        /// Memory kind: episodic, semantic, procedural, working, project, strategic
        kind: String,
        /// Memory content (plain text)
        content: Option<String>,
        /// Read memory content from a UTF-8 file
        #[arg(long, value_name = "PATH", conflicts_with = "content")]
        content_file: Option<PathBuf>,
        /// Short abstraction or summary
        #[arg(long)]
        abstraction: Option<String>,
        /// Retrieval cue anchors
        #[arg(long = "cue")]
        cue: Vec<String>,
        #[arg(long)]
        confidence: Option<f64>,
        /// Verification: unverified, verified, user_provided, ai_generated, inference, conflicting, outdated
        #[arg(long)]
        verification: Option<String>,
        #[arg(long)]
        importance: Option<f64>,
        #[arg(long)]
        valid_from: Option<String>,
        #[arg(long)]
        valid_to: Option<String>,
        /// Attach a source document
        #[arg(long)]
        source_doc: Option<String>,
        /// Locator inside the source document
        #[arg(long, requires = "source_doc")]
        locator: Option<String>,
        /// Verbatim quote from the source
        #[arg(long, requires = "source_doc")]
        quote: Option<String>,
        #[arg(long = "tag")]
        tag: Vec<String>,
    },
    /// Read a memory, optionally with revisions and sources
    Get {
        id: String,
        #[arg(long)]
        revisions: bool,
        #[arg(long)]
        sources: bool,
    },
    /// List memories
    List {
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        verification: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        include_archived: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Substring search over memories
    Search {
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Update a memory (creates a new revision)
    Update {
        id: String,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        abstraction: Option<String>,
        #[arg(long)]
        confidence: Option<f64>,
        #[arg(long)]
        verification: Option<String>,
        #[arg(long)]
        importance: Option<f64>,
        /// Replace tags with these values
        #[arg(long = "tag")]
        tag: Vec<String>,
        /// Remove all tags
        #[arg(long, conflicts_with = "tag")]
        clear_tags: bool,
        /// Archive the memory (soft delete)
        #[arg(long, conflicts_with = "restore")]
        archive: bool,
        /// Restore an archived memory
        #[arg(long)]
        restore: bool,
        /// Revision note
        #[arg(long)]
        note: Option<String>,
    },
    /// Archive a memory (kept, hidden from default listings)
    Archive { id: String },
    /// Restore an archived memory
    Restore { id: String },
    /// Show revision history
    Revisions { id: String },
    /// Show linked sources
    Sources { id: String },
    /// Permanently delete a memory and its revisions
    Delete {
        id: String,
        /// Confirm irreversible deletion
        #[arg(long)]
        yes: bool,
    },
    /// Link two memories (related, contradicts, supersedes, derived_from)
    Link {
        from: String,
        to: String,
        #[arg(long = "type", default_value = "related")]
        link_type: String,
    },
    /// Show links for a memory
    Links { id: String },
    /// Merge one memory into another; the source is archived, not deleted
    Merge {
        source: String,
        target: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Find duplicate memories
    Duplicates,
    /// Find possible contradictions (advisory, needs review)
    Contradictions,
}

#[derive(Subcommand)]
enum AiCommand {
    /// Extract candidate memories from text
    Extract {
        /// Inline text
        content: Option<String>,
        /// Read text from a UTF-8 file
        #[arg(long, value_name = "PATH", conflicts_with = "content")]
        content_file: Option<PathBuf>,
        /// Store the extracted memories
        #[arg(long)]
        apply: bool,
    },
    /// Summarize a memory
    Summarize {
        id: String,
        /// Save the summary as the memory abstraction
        #[arg(long)]
        save: bool,
    },
    /// Suggest relationships among recent memories
    SuggestRelations {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Link the suggested pairs as related memories
        #[arg(long)]
        apply: bool,
    },
    /// Analyze deterministic contradiction candidates with the provider
    Contradictions {
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Propose consolidation for memories sharing a tag
    Consolidate {
        tag: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Merge the proposed memories into the keeper
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum EntityCommand {
    /// Create an entity
    Add {
        name: String,
        #[arg(long = "type", default_value = "concept")]
        entity_type: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long = "alias")]
        alias: Vec<String>,
    },
    /// Find an entity by name or alias, creating it when absent
    Resolve {
        name: String,
        #[arg(long = "type")]
        entity_type: Option<String>,
    },
    /// Read an entity
    Get {
        id: String,
        /// Include linked memories
        #[arg(long)]
        memories: bool,
    },
    /// List entities
    List {
        #[arg(long = "type")]
        entity_type: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Link a memory to an entity
    Link {
        memory_id: String,
        entity_id: String,
        #[arg(long, default_value = "mentioned")]
        role: String,
    },
    /// Unlink a memory from an entity
    Unlink {
        memory_id: String,
        entity_id: String,
        #[arg(long, default_value = "mentioned")]
        role: String,
    },
    /// Delete an entity plus its relationships and links
    Delete {
        id: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum RelCommand {
    /// Create a relationship: rel add <from-entity> <relation> <to-entity>
    Add {
        from: String,
        relation: String,
        to: String,
        #[arg(long)]
        confidence: Option<f64>,
        #[arg(long)]
        source_memory: Option<String>,
        #[arg(long)]
        valid_from: Option<String>,
        #[arg(long)]
        valid_to: Option<String>,
    },
    /// List relationships touching an entity
    List { entity_id: String },
    /// Delete a relationship
    Delete {
        id: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum GraphCommand {
    /// Show the neighborhood around an entity
    Show {
        entity_id: String,
        #[arg(long, default_value_t = 2)]
        depth: usize,
    },
    /// Validate graph consistency
    Validate,
}

#[derive(Subcommand)]
enum RecoveryCommand {
    /// Inspect the vault, its integrity and preserved copies
    Status,
    /// Verify a backup file without modifying it
    Verify { path: PathBuf },
    /// Restore a verified backup (keeps the replaced vault)
    Restore {
        path: PathBuf,
        /// Confirm replacing the vault
        #[arg(long)]
        yes: bool,
    },
    /// Export a diagnostic report
    Diagnose {
        /// Write to a file instead of stdout
        #[arg(long)]
        to: Option<PathBuf>,
    },
    /// Inspect or recover the desktop application binaries
    App {
        #[command(subcommand)]
        action: AppRecoveryCommand,
    },
}

#[derive(Subcommand)]
enum AppRecoveryCommand {
    /// Show the installation, active transaction and last startup
    Status,
    /// List finished update transactions
    History {
        /// Show at most this many recent entries
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Continue an interrupted automatic recovery
    Resume {
        /// Transaction id (default: the active transaction)
        transaction: Option<String>,
    },
    /// Restore the previous application version now
    Rollback {
        /// Confirm replacing the installed binaries
        #[arg(long)]
        yes: bool,
        /// Transaction id (default: the active transaction)
        transaction: Option<String>,
    },
    /// Forget a blocked target version after a rollback
    Clear,
}

fn run_recovery(config: &Config, action: &RecoveryCommand, json: bool) -> Result<()> {
    let database = config.database_path();
    let vault_dir = &config.vault_dir;

    match action {
        RecoveryCommand::Status => {
            let (info, database_error) = inspect_database(&database);
            let preserved = preserved_vaults(vault_dir);
            let status = serde_json::json!({
                "vault": vault_dir,
                "database": database,
                "initialized": database.exists(),
                "database_size": info.as_ref().map(|item| item.size_bytes),
                "schema_version": info.as_ref().map(|item| item.schema_version),
                "integrity_ok": database_error.is_none(),
                "integrity_error": database_error,
                "preserved": preserved
                    .iter()
                    .map(|(name, size)| serde_json::json!({ "name": name, "size": size }))
                    .collect::<Vec<_>>(),
            });
            if json {
                print_json(&status)?;
            } else {
                println!("vault:     {}", vault_dir.display());
                println!(
                    "database:  {} ({})",
                    database.display(),
                    if database.exists() {
                        "present"
                    } else {
                        "missing"
                    }
                );
                match &info {
                    Some(item) => println!(
                        "integrity: ok (schema v{}, {} bytes)",
                        item.schema_version, item.size_bytes
                    ),
                    None => println!(
                        "integrity: {}",
                        database_error.as_deref().unwrap_or("not checked")
                    ),
                }
                if preserved.is_empty() {
                    println!("preserved: none");
                } else {
                    for (name, size) in &preserved {
                        println!("preserved: {name} ({size} bytes)");
                    }
                }
            }
        }
        RecoveryCommand::Verify { path } => {
            let info = khemnora_core::backup::inspect_database(path)?;
            if json {
                print_json(&serde_json::json!({
                    "path": path,
                    "verified": true,
                    "schema_version": info.schema_version,
                    "size_bytes": info.size_bytes,
                }))?;
            } else {
                println!(
                    "verified: {} (schema v{}, {} bytes)",
                    path.display(),
                    info.schema_version,
                    info.size_bytes
                );
            }
        }
        RecoveryCommand::Restore { path, yes } => {
            if !yes {
                bail!(
                    "recovery restore replaces the vault at {}.\nRe-run with `--yes` to confirm; the previous vault is preserved.",
                    database.display()
                );
            }
            let outcome = khemnora_core::backup::restore_database(&database, path)?;
            if json {
                print_json(&serde_json::json!({
                    "database": database,
                    "schema_version": outcome.schema_version,
                    "preserved": outcome.preserved,
                }))?;
            } else {
                println!(
                    "restored: {} (schema v{})",
                    database.display(),
                    outcome.schema_version
                );
                if let Some(preserved) = outcome.preserved {
                    println!("previous vault: {}", preserved.display());
                }
            }
        }
        RecoveryCommand::Diagnose { to } => {
            let (info, database_error) = inspect_database(&database);
            let wal = sidecar_size(&database, "-wal");
            let shm = sidecar_size(&database, "-shm");
            let report = serde_json::json!({
                "generated_at": khemnora_core::now_rfc3339(),
                "app_version": env!("CARGO_PKG_VERSION"),
                "vault": vault_dir,
                "database": database,
                "database_exists": database.exists(),
                "database_size": info.as_ref().map(|item| item.size_bytes),
                "wal_size": wal,
                "shm_size": shm,
                "schema_version": info.as_ref().map(|item| item.schema_version),
                "integrity_ok": database_error.is_none(),
                "integrity_error": database_error,
                "preserved": preserved_vaults(vault_dir)
                    .iter()
                    .map(|(name, size)| serde_json::json!({ "name": name, "size": size }))
                    .collect::<Vec<_>>(),
            });
            match to {
                Some(path) => {
                    std::fs::write(
                        path,
                        format!("{}\n", serde_json::to_string_pretty(&report)?),
                    )?;
                    if !json {
                        println!("diagnostic report: {}", path.display());
                    } else {
                        print_json(&report)?;
                    }
                }
                None => print_json(&report)?,
            }
        }
        RecoveryCommand::App { action } => {
            run_app_recovery(action, json)?;
        }
    }
    Ok(())
}

fn run_app_recovery(action: &AppRecoveryCommand, json: bool) -> Result<()> {
    use khemnora_supervisor::{Layout, RecoveryRoot, State, SupervisorOptions};

    let root = RecoveryRoot::for_current_user()?;
    match action {
        AppRecoveryCommand::Status => {
            let state = State::load(&root)?;
            let startup = khemnora_supervisor::health::read_startup(&root)?;
            let health = khemnora_supervisor::health::read_health(&root)?;
            let history = khemnora_supervisor::state::read_history(&root)?;
            let last = history.last();
            let report = serde_json::json!({
                "recovery_root": root.path(),
                "active": state.active,
                "last_good_version": state.last_good_version,
                "blocked_target": state.blocked_target,
                "startup": startup,
                "health": health,
                "last_transaction": last,
            });
            if json {
                print_json(&report)?;
            } else {
                println!("recovery:    {}", root.path().display());
                match &state.active {
                    Some(active) => println!(
                        "update:      {} -> {} ({:?}, attempt {})",
                        active.previous_version,
                        active.target_version,
                        active.phase,
                        active.attempts
                    ),
                    None => println!("update:      none active"),
                }
                println!(
                    "known good:  {}",
                    state.last_good_version.as_deref().unwrap_or("unknown")
                );
                println!(
                    "blocked:     {}",
                    state.blocked_target.as_deref().unwrap_or("none")
                );
                if let Some(startup) = &startup {
                    println!(
                        "started:     {} (pid {}, vault {})",
                        startup.version,
                        startup.pid,
                        if startup.vault_open {
                            "open"
                        } else {
                            "unavailable"
                        }
                    );
                } else {
                    println!("started:     no startup record");
                }
                match last {
                    Some(entry) => println!(
                        "last result: {:?} {} -> {}",
                        entry.outcome, entry.from_version, entry.target_version
                    ),
                    None => println!("last result: none"),
                }
            }
        }
        AppRecoveryCommand::History { limit } => {
            let history = khemnora_supervisor::state::read_history(&root)?;
            let start = history.len().saturating_sub(*limit);
            let entries = &history[start..];
            if json {
                print_json(entries)?;
            } else if entries.is_empty() {
                println!("no update history");
            } else {
                for entry in entries {
                    println!(
                        "{}  {:?}  {} -> {}  attempts={} restored={} relaunched={}{}",
                        entry.finished_at,
                        entry.outcome,
                        entry.from_version,
                        entry.target_version,
                        entry.attempts,
                        entry.restored,
                        entry.relaunched,
                        entry
                            .error
                            .as_deref()
                            .map(|error| format!("  error: {error}"))
                            .unwrap_or_default()
                    );
                }
            }
        }
        AppRecoveryCommand::Resume { transaction } => {
            let state = State::load(&root)?;
            let active = state
                .active
                .ok_or_else(|| anyhow::anyhow!("no active update transaction"))?;
            let id = transaction.clone().unwrap_or_else(|| active.id.clone());
            let layout = Layout::new(root.clone(), &active.install_dir)?;
            let exe = layout.app_exe(&active.app_exe)?;
            if !khemnora_supervisor::process::processes_for_exe(&exe).is_empty() {
                bail!(
                    "KHEMNORA is still running from {}; close it before resuming recovery",
                    exe.display()
                );
            }
            let outcome =
                khemnora_supervisor::supervise(&layout, &id, &SupervisorOptions::default())?;
            print_outcome(&outcome, json)?;
        }
        AppRecoveryCommand::Rollback { yes, transaction } => {
            if !yes {
                bail!(
                    "recovery app rollback replaces the installed application binaries.\nRe-run with `--yes` to confirm; the vault is not touched."
                );
            }
            let state = State::load(&root)?;
            let active = state
                .active
                .ok_or_else(|| anyhow::anyhow!("no active update transaction"))?;
            let id = transaction.clone().unwrap_or_else(|| active.id.clone());
            let layout = Layout::new(root.clone(), &active.install_dir)?;
            let outcome =
                khemnora_supervisor::rollback_now(&layout, &id, &SupervisorOptions::default())?;
            print_outcome(&outcome, json)?;
        }
        AppRecoveryCommand::Clear => {
            let _lock = khemnora_supervisor::lock::TransactionLock::acquire(
                root.path(),
                std::time::Duration::from_secs(2),
            )?;
            let mut state = State::load(&root)?;
            if state
                .active
                .as_ref()
                .is_some_and(|active| active.phase.is_active())
            {
                bail!(
                    "an update is still active; run `khem recovery app resume` or `khem recovery app rollback --yes` first"
                );
            }
            state.active = None;
            state.blocked_target = None;
            state.save(&root)?;
            root.clear_cancel();
            if json {
                print_json(&serde_json::json!({ "cleared": true, "recovery_root": root.path() }))?;
            } else {
                println!("cleared application update state");
            }
        }
    }
    Ok(())
}

fn print_outcome(outcome: &khemnora_supervisor::Outcome, json: bool) -> Result<()> {
    use khemnora_supervisor::Outcome;
    if json {
        return print_json(outcome);
    }
    match outcome {
        Outcome::Committed { version } => println!("update committed: {version}"),
        Outcome::RolledBack {
            version,
            attempts,
            relaunched,
        } => println!(
            "rolled back to {version} after {attempts} attempt(s); restart verified: {relaunched}"
        ),
        Outcome::Failed { error } => println!("recovery failed: {error}"),
        Outcome::Cancelled { reason } => println!("cancelled: {reason}"),
        Outcome::NothingToDo => println!("nothing to do"),
    }
    Ok(())
}

fn inspect_database(path: &Path) -> (Option<khemnora_core::backup::DatabaseInfo>, Option<String>) {
    if !path.exists() {
        return (
            None,
            Some(format!("database not found: {}", path.display())),
        );
    }
    match khemnora_core::backup::inspect_database(path) {
        Ok(info) => (Some(info), None),
        Err(error) => (None, Some(error.to_string())),
    }
}

fn preserved_vaults(vault_dir: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(vault_dir) else {
        return Vec::new();
    };
    let mut preserved: Vec<(String, u64)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("khemnora.db.pre-restore-") || name.ends_with("-wal") {
                return None;
            }
            let size = entry.metadata().ok()?.len();
            Some((name, size))
        })
        .collect();
    preserved.sort();
    preserved
}

fn sidecar_size(database: &Path, suffix: &str) -> u64 {
    let mut name = database.as_os_str().to_os_string();
    name.push(suffix);
    std::fs::metadata(PathBuf::from(name))
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = Config::load(cli.vault.clone())?;

    if matches!(cli.command, Command::Init) {
        config.save()?;
        let mut store = Store::open(&config.database_path())?;
        let outcome = store.migrate()?;
        if cli.json {
            print_json(&serde_json::json!({
                "vault": config.vault_dir,
                "database": config.database_path(),
                "applied_migrations": outcome.applied,
                "schema_version": outcome.current_version,
            }))?;
        } else {
            println!("vault:    {}", config.vault_dir.display());
            println!("database: {}", config.database_path().display());
            println!("schema:   v{}", outcome.current_version);
            if outcome.applied.is_empty() {
                println!("status:   already initialized");
            } else {
                println!("status:   initialized");
            }
        }
        return Ok(());
    }

    if let Command::Recovery(action) = &cli.command {
        return run_recovery(&config, action, cli.json);
    }

    if let Command::Restore { from, yes } = &cli.command {
        if !*yes {
            bail!(
                "restore replaces the vault at {}.\nRe-run with `--yes` to confirm; the previous vault is preserved.",
                config.database_path().display()
            );
        }
        let outcome = khemnora_core::backup::restore_database(&config.database_path(), from)?;
        if cli.json {
            print_json(&serde_json::json!({
                "database": config.database_path(),
                "schema_version": outcome.schema_version,
                "preserved": outcome.preserved,
            }))?;
        } else {
            println!(
                "restored: {} (schema v{})",
                config.database_path().display(),
                outcome.schema_version
            );
            if let Some(preserved) = outcome.preserved {
                println!("previous vault: {}", preserved.display());
            }
        }
        return Ok(());
    }

    if !config.is_initialized() {
        bail!(
            "vault not initialized at {}.\nRun `khem init` first.",
            config.vault_dir.display()
        );
    }

    let mut store = Store::open(&config.database_path())?;
    // Apply pending migrations so upgrades keep working. Idempotent.
    store.migrate()?;
    let actor = config.default_actor.clone();

    match cli.command {
        Command::Init => unreachable!("handled above"),
        Command::Restore { .. } => unreachable!("handled above"),
        Command::Recovery(_) => unreachable!("handled above"),
        Command::Config => {
            let info = serde_json::json!({
                "vault": &config.vault_dir,
                "database": config.database_path(),
                "actor": actor,
                "schema_version": store.schema_version()?,
                "ai": &config.ai,
            });
            if cli.json {
                print_json(&info)?;
            } else {
                println!("vault:    {}", config.vault_dir.display());
                println!("database: {}", config.database_path().display());
                println!("actor:    {actor}");
                println!("schema:   v{}", store.schema_version()?);
                match &config.ai {
                    Some(ai) => {
                        println!("ai:       {} {} ({})", ai.provider, ai.model, ai.base_url)
                    }
                    None => println!("ai:       not configured"),
                }
            }
        }
        Command::Stats => {
            let stats = store.stats()?;
            if cli.json {
                print_json(&stats)?;
            } else {
                println!(
                    "memories:  {} ({} active, {} archived)",
                    stats.memories_total, stats.memories_active, stats.memories_archived
                );
                println!("documents: {}", stats.documents);
                println!("tags:      {}", stats.tags);
                println!("revisions: {}", stats.revisions);
                println!("audit:     {}", stats.audit_entries);
            }
        }
        Command::Backup { to } => {
            let bytes = store.backup(&to)?;
            khemnora_core::backup::verify_backup(&to)?;
            if cli.json {
                print_json(&serde_json::json!({ "path": to, "bytes": bytes }))?;
            } else {
                println!("backup: {} ({} bytes, verified)", to.display(), bytes);
            }
        }
        Command::Audit { limit } => {
            let entries = store.audit_entries(limit)?;
            if cli.json {
                print_json(&entries)?;
            } else {
                for entry in entries {
                    println!(
                        "{}  {}  {}  {}{}",
                        entry.at,
                        entry.actor,
                        entry.action,
                        entry.entity_type,
                        entry
                            .entity_id
                            .map(|id| format!(" {id}"))
                            .unwrap_or_default()
                    );
                }
            }
        }
        Command::Index { rebuild } => {
            let embedder = HashingEmbedder::default();
            let report = if rebuild {
                store.rebuild_index(&embedder)?
            } else {
                store.reindex(&embedder)?
            };
            if cli.json {
                print_json(&report)?;
            } else {
                println!(
                    "indexed: {} memories scanned, {} FTS rows updated, {} embeddings updated",
                    report.memories_scanned, report.fts_updated, report.embeddings_updated
                );
            }
        }
        Command::Search {
            query,
            kind,
            verification,
            tag,
            entity,
            cue,
            valid_at,
            include_archived,
            graph,
            adaptive,
            sources,
            rerank,
            limit,
            candidates,
        } => {
            let embedder = HashingEmbedder::default();
            // Keep the derived index fresh; indexing is incremental.
            store.reindex(&embedder)?;
            let retrieval_query = RetrievalQuery {
                text: Some(query),
                kind: kind.map(|k| k.parse()).transpose()?,
                verification: verification.map(|v| v.parse()).transpose()?,
                tag,
                entity_id: entity,
                cue,
                valid_at,
                include_archived,
                graph_expand: graph,
                adaptive,
                include_sources: sources,
                rerank,
                limit,
                candidate_pool: candidates,
            };
            let result = store.hybrid_search(&retrieval_query, &embedder)?;
            if cli.json {
                print_json(&result)?;
            } else if result.hits.is_empty() {
                println!("no matches");
            } else {
                for (rank, hit) in result.hits.iter().enumerate() {
                    println!(
                        "{}. score {:.3}  [{}]  {}",
                        rank + 1,
                        hit.score,
                        hit.channels.join(","),
                        truncate(&hit.memory.content, 70)
                    );
                    println!(
                        "   {}  [{}]  r{}",
                        hit.memory.id, hit.memory.kind, hit.memory.revision
                    );
                    if let Some(similarity) = hit.vector_similarity {
                        println!("   vector similarity: {similarity:.3}");
                    }
                    for source in &hit.sources {
                        println!(
                            "   source: doc={} locator={}",
                            source.document_id.clone().unwrap_or_else(|| "-".into()),
                            source.locator.clone().unwrap_or_else(|| "-".into())
                        );
                    }
                }
                if result.adaptive_expanded {
                    println!(
                        "(expanded adaptively through {} entities)",
                        result.expanded_entities.len()
                    );
                }
            }
        }
        Command::Context {
            task,
            query,
            profile,
            budget,
            max_memories,
            sources,
            no_progressive,
            no_rerank,
        } => {
            let embedder = HashingEmbedder::default();
            let tokenizer = HeuristicTokenizer;
            // Keep the derived index fresh before assembling.
            store.reindex(&embedder)?;

            let mut request = ContextRequest::new(task).with_profile(parse_profile(&profile)?);
            if let Some(query) = query {
                request.query = RetrievalQuery::for_text(query);
            }
            if let Some(budget) = budget {
                request.token_budget = budget;
            }
            if let Some(max_memories) = max_memories {
                request.max_memories = max_memories;
            }
            if sources {
                request.include_sources = true;
            }
            request.progressive = !no_progressive;
            request.rerank = !no_rerank;

            let context = store.assemble_context(&request, &tokenizer, &embedder)?;
            if cli.json {
                print_json(&context)?;
            } else {
                print!("{}", context.render());
            }
        }
        Command::Handoff {
            task,
            query,
            budget,
            max_items,
        } => {
            let embedder = HashingEmbedder::default();
            let tokenizer = HeuristicTokenizer;
            store.reindex(&embedder)?;

            let mut request = HandoffRequest::new(task).with_budget(budget);
            request.max_items = max_items;
            if let Some(query) = query {
                request.query = RetrievalQuery::for_text(query);
            }
            let package = store.build_handoff(&request, &tokenizer, &embedder)?;
            if cli.json {
                print_json(&package)?;
            } else {
                println!("{}", package.render());
            }
        }
        Command::Evaluate {
            task,
            relevant,
            budget,
        } => {
            let embedder = HashingEmbedder::default();
            let tokenizer = HeuristicTokenizer;
            store.reindex(&embedder)?;

            let case = EvaluationCase::new(&task, RetrievalQuery::for_text(&task), relevant);
            let report = store.evaluate_context_strategies(&case, budget, &tokenizer, &embedder)?;
            if cli.json {
                print_json(&report)?;
            } else {
                println!("case: {}  budget: {}", report.case, report.token_budget);
                for metrics in report.metrics {
                    println!(
                        "{:<12} tokens {:>6}  memories {:>3}  precision {:.2}  recall {:.2}  ({}/{})",
                        format!("{:?}", metrics.strategy),
                        metrics.tokens_used,
                        metrics.memories_included,
                        metrics.precision,
                        metrics.recall,
                        metrics.relevant_found,
                        metrics.relevant_total
                    );
                }
            }
        }
        Command::Mcp => {
            let permissions = match std::env::var("KHEMNORA_MCP_CAPABILITIES") {
                Ok(value) => khemnora_core::security::PermissionPolicy::from_csv(&value)?,
                Err(_) => khemnora_core::security::PermissionPolicy::allow_all(),
            };
            khemnora_core::mcp::serve_stdio_with_permissions(store, permissions)?;
        }
        Command::Ai(cmd) => run_ai(&mut store, cmd, &config, cli.json)?,
        Command::Doc(cmd) => run_doc(&mut store, cmd, &actor, cli.json)?,
        Command::Mem(cmd) => run_mem(&mut store, cmd, &actor, cli.json)?,
        Command::Entity(cmd) => run_entity(&mut store, cmd, &actor, cli.json)?,
        Command::Rel(cmd) => run_rel(&mut store, cmd, &actor, cli.json)?,
        Command::Graph(cmd) => run_graph(&store, cmd, cli.json)?,
    }

    Ok(())
}

fn run_doc(store: &mut Store, cmd: DocCommand, actor: &str, json: bool) -> Result<()> {
    match cmd {
        DocCommand::Add {
            title,
            content,
            content_file,
            origin,
            media_type,
        } => {
            let content = read_content(content, content_file)?;
            let mut new = NewDocument::new(title, content);
            new.media_type = media_type;
            new.origin = origin;
            let document = store.add_document(&new, actor)?;
            if json {
                print_json(&document)?;
            } else {
                println!("{}  {}", document.id, document.title);
                println!("  hash: {}", document.content_hash);
            }
        }
        DocCommand::Get { id } => {
            let document = store
                .get_document(&id)?
                .with_context(|| format!("document {id} not found"))?;
            if json {
                print_json(&document)?;
            } else {
                println!("{}  {}", document.id, document.title);
                println!("media:  {}", document.media_type);
                if let Some(origin) = &document.origin {
                    println!("origin: {origin}");
                }
                println!("hash:   {}", document.content_hash);
                println!();
                println!("{}", document.content);
            }
        }
        DocCommand::List { limit, offset } => {
            let documents = store.list_documents(limit, offset)?;
            if json {
                print_json(&documents)?;
            } else if documents.is_empty() {
                println!("no documents");
            } else {
                for doc in documents {
                    println!(
                        "{}  {}  {}",
                        doc.id,
                        truncate(&doc.title, 40),
                        doc.created_at
                    );
                }
            }
        }
        DocCommand::Delete { id, yes } => {
            if !yes {
                bail!(
                    "refusing irreversible delete of document {id}. Re-run with --yes to confirm."
                );
            }
            if store.delete_document(&id, actor)? {
                println!("deleted document {id}");
            } else {
                println!("document {id} not found");
            }
        }
    }
    Ok(())
}

fn run_mem(store: &mut Store, cmd: MemCommand, actor: &str, json: bool) -> Result<()> {
    match cmd {
        MemCommand::Add {
            kind,
            content,
            content_file,
            abstraction,
            cue,
            confidence,
            verification,
            importance,
            valid_from,
            valid_to,
            source_doc,
            locator,
            quote,
            tag,
        } => {
            let kind: MemoryKind = kind.parse()?;
            let content = read_content(content, content_file)?;
            let mut new = NewMemory::new(kind, content);
            new.abstraction = abstraction;
            new.cue_anchors = cue;
            if let Some(confidence) = confidence {
                new.confidence = confidence;
            }
            if let Some(verification) = verification {
                new.verification = verification.parse::<VerificationStatus>()?;
            }
            if let Some(importance) = importance {
                new.importance = importance;
            }
            new.valid_from = valid_from;
            new.valid_to = valid_to;
            new.tags = tag;

            let memory = store.create_memory(&new, actor)?;
            if let Some(document_id) = source_doc {
                store.attach_source(
                    &memory.id,
                    Some(&document_id),
                    locator.as_deref(),
                    quote.as_deref(),
                    actor,
                )?;
            }
            if json {
                print_json(&memory)?;
            } else {
                println!("created {}", memory.id);
                print_memory_summary(&memory);
            }
        }
        MemCommand::Get {
            id,
            revisions,
            sources,
        } => {
            let memory = store
                .get_memory(&id)?
                .with_context(|| format!("memory {id} not found"))?;
            let revisions = if revisions {
                Some(store.memory_revisions(&id)?)
            } else {
                None
            };
            let sources = if sources {
                Some(store.memory_sources(&id)?)
            } else {
                None
            };
            if json {
                print_json(&serde_json::json!({
                    "memory": memory,
                    "revisions": revisions,
                    "sources": sources,
                }))?;
            } else {
                print_memory_summary(&memory);
                if let Some(revisions) = revisions {
                    println!();
                    println!("revisions:");
                    for revision in revisions {
                        println!(
                            "  r{}  {}  {}  {}",
                            revision.revision,
                            revision.change_kind,
                            revision.changed_at,
                            revision.note.unwrap_or_default()
                        );
                    }
                }
                if let Some(sources) = sources {
                    println!();
                    println!("sources:");
                    for source in sources {
                        println!(
                            "  #{}  doc={}  locator={}",
                            source.id,
                            source.document_id.unwrap_or_else(|| "-".into()),
                            source.locator.unwrap_or_else(|| "-".into())
                        );
                    }
                }
            }
        }
        MemCommand::List {
            kind,
            verification,
            tag,
            include_archived,
            limit,
            offset,
        } => {
            let filter = MemoryFilter {
                kind: kind.map(|k| k.parse()).transpose()?,
                verification: verification.map(|v| v.parse()).transpose()?,
                tag,
                include_archived,
                limit,
                offset,
            };
            let memories = store.list_memories(&filter)?;
            if json {
                print_json(&memories)?;
            } else if memories.is_empty() {
                println!("no memories");
            } else {
                for memory in memories {
                    print_memory_line(&memory);
                }
            }
        }
        MemCommand::Search { query, limit } => {
            let memories = store.search_memories(&query, limit)?;
            if json {
                print_json(&memories)?;
            } else if memories.is_empty() {
                println!("no matches");
            } else {
                for memory in memories {
                    print_memory_line(&memory);
                }
            }
        }
        MemCommand::Update {
            id,
            content,
            abstraction,
            confidence,
            verification,
            importance,
            tag,
            clear_tags,
            archive,
            restore,
            note,
        } => {
            let tags = if clear_tags {
                Some(Vec::new())
            } else if !tag.is_empty() {
                Some(tag)
            } else {
                None
            };
            let patch = MemoryPatch {
                content,
                abstraction,
                confidence,
                verification: verification.map(|v| v.parse()).transpose()?,
                importance,
                tags,
                archive,
                restore,
                change_note: note,
                ..Default::default()
            };
            let memory = store.update_memory(&id, &patch, actor)?;
            if json {
                print_json(&memory)?;
            } else {
                println!("updated {} (revision {})", memory.id, memory.revision);
                print_memory_summary(&memory);
            }
        }
        MemCommand::Archive { id } => {
            let memory = store.archive_memory(&id, actor)?;
            println!("archived {} (revision {})", memory.id, memory.revision);
        }
        MemCommand::Restore { id } => {
            let memory = store.restore_memory(&id, actor)?;
            println!("restored {} (revision {})", memory.id, memory.revision);
        }
        MemCommand::Revisions { id } => {
            let revisions = store.memory_revisions(&id)?;
            if json {
                print_json(&revisions)?;
            } else if revisions.is_empty() {
                println!("no revisions for {id}");
            } else {
                for revision in revisions {
                    println!(
                        "r{}  {}  {}  {}",
                        revision.revision,
                        revision.change_kind,
                        revision.changed_at,
                        revision.note.unwrap_or_default()
                    );
                }
            }
        }
        MemCommand::Sources { id } => {
            let sources = store.memory_sources(&id)?;
            if json {
                print_json(&sources)?;
            } else if sources.is_empty() {
                println!("no sources for {id}");
            } else {
                for source in sources {
                    println!(
                        "#{}  doc={}  locator={}  quote={}",
                        source.id,
                        source.document_id.unwrap_or_else(|| "-".into()),
                        source.locator.unwrap_or_else(|| "-".into()),
                        source.quote.unwrap_or_else(|| "-".into())
                    );
                }
            }
        }
        MemCommand::Delete { id, yes } => {
            if !yes {
                bail!("refusing irreversible delete of memory {id}. Re-run with --yes to confirm.");
            }
            if store.delete_memory(&id, actor)? {
                println!("deleted memory {id}");
            } else {
                println!("memory {id} not found");
            }
        }
        MemCommand::Link {
            from,
            to,
            link_type,
        } => {
            let link = store.link_memories(&from, &to, &link_type, actor)?;
            if json {
                print_json(&link)?;
            } else {
                println!(
                    "linked {} -> {} ({})",
                    link.from_memory_id, link.to_memory_id, link.link_type
                );
            }
        }
        MemCommand::Links { id } => {
            let links = store.memory_links(&id)?;
            if json {
                print_json(&links)?;
            } else if links.is_empty() {
                println!("no links for {id}");
            } else {
                for link in links {
                    println!(
                        "{} -> {}  ({})  {}",
                        link.from_memory_id, link.to_memory_id, link.link_type, link.created_at
                    );
                }
            }
        }
        MemCommand::Merge {
            source,
            target,
            note,
        } => {
            let merged = store.merge_memories(&source, &target, note.as_deref(), actor)?;
            if json {
                print_json(&merged)?;
            } else {
                println!("merged {source} into {target}");
                print_memory_summary(&merged);
            }
        }
        MemCommand::Duplicates => {
            let groups = store.find_duplicate_memories()?;
            if json {
                print_json(&groups)?;
            } else if groups.is_empty() {
                println!("no duplicates");
            } else {
                for group in groups {
                    println!(
                        "duplicate group ({} memories, normalized: {}):",
                        group.memories.len(),
                        truncate(&group.normalized, 60)
                    );
                    for memory in group.memories {
                        print_memory_line(&memory);
                    }
                }
            }
        }
        MemCommand::Contradictions => {
            let candidates = store.find_contradictions()?;
            if json {
                print_json(&candidates)?;
            } else if candidates.is_empty() {
                println!("no contradiction candidates");
            } else {
                for candidate in candidates {
                    println!("score {:.2}  {}", candidate.score, candidate.reason);
                    print_memory_line(&candidate.memory_a);
                    print_memory_line(&candidate.memory_b);
                }
            }
        }
    }
    Ok(())
}

fn run_ai(store: &mut Store, cmd: AiCommand, config: &Config, json: bool) -> Result<()> {
    let ai_config = config.ai.as_ref().with_context(|| {
        format!(
            "no AI provider configured; add an [ai] section with base_url and model to {}",
            config.config_path().display()
        )
    })?;
    let provider = provider_from_config(ai_config)?;
    let actor = config.default_actor.as_str();

    match cmd {
        AiCommand::Extract {
            content,
            content_file,
            apply,
        } => {
            let text = read_content(content, content_file)?;
            let result = extract_memories(provider.as_ref(), &text)?;
            if apply {
                for extracted in &result.memories {
                    let mut new = NewMemory::new(extracted.kind, extracted.content.clone());
                    new.confidence = extracted.confidence;
                    new.tags = extracted.tags.clone();
                    new.cue_anchors = extracted.cue_anchors.clone();
                    new.verification = VerificationStatus::AiGenerated;
                    store.create_memory(&new, actor)?;
                }
            }
            if json {
                print_json(&result)?;
            } else {
                println!("model: {}", result.model);
                for extracted in &result.memories {
                    println!(
                        "- [{}] {}  (confidence {:.2})",
                        extracted.kind, extracted.content, extracted.confidence
                    );
                }
                if apply {
                    println!("stored {} memories", result.memories.len());
                }
            }
        }
        AiCommand::Summarize { id, save } => {
            let memory = store
                .get_memory(&id)?
                .with_context(|| format!("memory {id} not found"))?;
            let summary = summarize_memory(provider.as_ref(), &memory)?;
            if save {
                let patch = MemoryPatch {
                    abstraction: Some(summary.clone()),
                    change_note: Some("AI summary".to_string()),
                    ..Default::default()
                };
                store.update_memory(&id, &patch, actor)?;
            }
            if json {
                print_json(&serde_json::json!({
                    "memory_id": id,
                    "summary": summary,
                    "saved": save,
                }))?;
            } else {
                println!("{summary}");
                if save {
                    println!("saved as abstraction of {id}");
                }
            }
        }
        AiCommand::SuggestRelations { limit, apply } => {
            let filter = MemoryFilter {
                limit,
                ..Default::default()
            };
            let memories = store.list_memories(&filter)?;
            let suggestions = suggest_relationships(provider.as_ref(), &memories)?;
            if apply {
                for suggestion in &suggestions {
                    store.link_memories(
                        &suggestion.from_memory_id,
                        &suggestion.to_memory_id,
                        &suggestion.relation,
                        actor,
                    )?;
                }
            }
            if json {
                print_json(&suggestions)?;
            } else if suggestions.is_empty() {
                println!("no suggestions");
            } else {
                for suggestion in &suggestions {
                    println!(
                        "{} -> {}  [{}]  {:.2}  {}",
                        suggestion.from_memory_id,
                        suggestion.to_memory_id,
                        suggestion.relation,
                        suggestion.confidence,
                        suggestion.rationale
                    );
                }
                if apply {
                    println!("linked {} pairs", suggestions.len());
                }
            }
        }
        AiCommand::Contradictions { limit } => {
            let candidates = store.find_contradictions()?;
            let mut analyses = Vec::new();
            for candidate in candidates.iter().take(limit) {
                let analysis = analyze_contradictions(
                    provider.as_ref(),
                    &candidate.memory_a,
                    &candidate.memory_b,
                )?;
                analyses.push(serde_json::json!({
                    "memory_a": candidate.memory_a.id,
                    "memory_b": candidate.memory_b.id,
                    "heuristic_reason": candidate.reason,
                    "analysis": analysis,
                }));
            }
            if json {
                print_json(&analyses)?;
            } else if analyses.is_empty() {
                println!("no contradiction candidates");
            } else {
                for entry in &analyses {
                    println!("{}", serde_json::to_string_pretty(entry)?);
                }
            }
        }
        AiCommand::Consolidate { tag, limit, apply } => {
            let filter = MemoryFilter {
                tag: Some(tag.clone()),
                limit,
                ..Default::default()
            };
            let memories = store.list_memories(&filter)?;
            if memories.len() < 2 {
                bail!("need at least two memories tagged `{tag}` to consolidate");
            }
            let plan = consolidate_memories(provider.as_ref(), &memories)?;
            if apply {
                for merge_id in &plan.merge_memory_ids {
                    store.merge_memories(
                        merge_id,
                        &plan.keep_memory_id,
                        Some(&plan.rationale),
                        actor,
                    )?;
                }
            }
            if json {
                print_json(&plan)?;
            } else {
                println!("keep:  {}", plan.keep_memory_id);
                for id in &plan.merge_memory_ids {
                    println!("merge: {id}");
                }
                println!("why:   {}", plan.rationale);
                if apply {
                    println!("applied");
                }
            }
        }
    }
    Ok(())
}

fn run_entity(store: &mut Store, cmd: EntityCommand, actor: &str, json: bool) -> Result<()> {
    match cmd {
        EntityCommand::Add {
            name,
            entity_type,
            description,
            alias,
        } => {
            let mut new = NewEntity::new(name, entity_type);
            new.description = description;
            new.aliases = alias;
            let entity = store.create_entity(&new, actor)?;
            if json {
                print_json(&entity)?;
            } else {
                print_entity(&entity);
            }
        }
        EntityCommand::Resolve { name, entity_type } => {
            let entity = store.resolve_entity(&name, entity_type.as_deref(), actor)?;
            if json {
                print_json(&entity)?;
            } else {
                print_entity(&entity);
            }
        }
        EntityCommand::Get { id, memories } => {
            let entity = store
                .get_entity(&id)?
                .with_context(|| format!("entity {id} not found"))?;
            let memories = if memories {
                Some(store.entity_memories(&id, 100)?)
            } else {
                None
            };
            if json {
                print_json(&serde_json::json!({ "entity": entity, "memories": memories }))?;
            } else {
                print_entity(&entity);
                if let Some(memories) = memories {
                    println!();
                    println!("memories:");
                    for memory in memories {
                        print_memory_line(&memory);
                    }
                }
            }
        }
        EntityCommand::List {
            entity_type,
            limit,
            offset,
        } => {
            let entities = store.list_entities(entity_type.as_deref(), limit, offset)?;
            if json {
                print_json(&entities)?;
            } else if entities.is_empty() {
                println!("no entities");
            } else {
                for entity in entities {
                    println!("{}  [{}]  {}", entity.id, entity.entity_type, entity.name);
                }
            }
        }
        EntityCommand::Link {
            memory_id,
            entity_id,
            role,
        } => {
            let inserted = store.link_memory_entity(&memory_id, &entity_id, &role, actor)?;
            println!(
                "{} memory {} to entity {} ({})",
                if inserted { "linked" } else { "already linked" },
                memory_id,
                entity_id,
                role
            );
        }
        EntityCommand::Unlink {
            memory_id,
            entity_id,
            role,
        } => {
            let removed = store.unlink_memory_entity(&memory_id, &entity_id, &role, actor)?;
            println!("{}", if removed { "unlinked" } else { "no such link" });
        }
        EntityCommand::Delete { id, yes } => {
            if !yes {
                bail!("refusing to delete entity {id} and its relationships. Re-run with --yes.");
            }
            if store.delete_entity(&id, actor)? {
                println!("deleted entity {id}");
            } else {
                println!("entity {id} not found");
            }
        }
    }
    Ok(())
}

fn run_rel(store: &mut Store, cmd: RelCommand, actor: &str, json: bool) -> Result<()> {
    match cmd {
        RelCommand::Add {
            from,
            relation,
            to,
            confidence,
            source_memory,
            valid_from,
            valid_to,
        } => {
            let mut new = NewRelationship::new(from, relation, to);
            if let Some(confidence) = confidence {
                new.confidence = confidence;
            }
            new.source_memory_id = source_memory;
            new.valid_from = valid_from;
            new.valid_to = valid_to;
            let relationship = store.create_relationship(&new, actor)?;
            if json {
                print_json(&relationship)?;
            } else {
                println!(
                    "{}  {} --{}--> {}",
                    relationship.id,
                    relationship.from_entity_id,
                    relationship.relation_type,
                    relationship.to_entity_id
                );
            }
        }
        RelCommand::List { entity_id } => {
            let relationships = store.relationships_for(&entity_id)?;
            if json {
                print_json(&relationships)?;
            } else if relationships.is_empty() {
                println!("no relationships for {entity_id}");
            } else {
                for relationship in relationships {
                    println!(
                        "{}  {} --{}--> {}  (confidence {})",
                        relationship.id,
                        relationship.from_entity_id,
                        relationship.relation_type,
                        relationship.to_entity_id,
                        relationship.confidence
                    );
                }
            }
        }
        RelCommand::Delete { id, yes } => {
            if !yes {
                bail!("refusing to delete relationship {id}. Re-run with --yes to confirm.");
            }
            if store.delete_relationship(&id, actor)? {
                println!("deleted relationship {id}");
            } else {
                println!("relationship {id} not found");
            }
        }
    }
    Ok(())
}

fn run_graph(store: &Store, cmd: GraphCommand, json: bool) -> Result<()> {
    match cmd {
        GraphCommand::Show { entity_id, depth } => {
            let neighborhood = store.graph_neighborhood(&entity_id, depth)?;
            if json {
                print_json(&neighborhood)?;
            } else {
                println!("root: {}  depth: {}", neighborhood.root, neighborhood.depth);
                println!("entities ({}):", neighborhood.entities.len());
                for entity in &neighborhood.entities {
                    println!("  {}  [{}]  {}", entity.id, entity.entity_type, entity.name);
                }
                println!("relationships ({}):", neighborhood.relationships.len());
                for relationship in &neighborhood.relationships {
                    println!(
                        "  {}  {} --{}--> {}",
                        relationship.id,
                        relationship.from_entity_id,
                        relationship.relation_type,
                        relationship.to_entity_id
                    );
                }
            }
        }
        GraphCommand::Validate => {
            let issues = store.validate_graph()?;
            if json {
                print_json(&issues)?;
            } else if issues.is_empty() {
                println!("graph consistent");
            } else {
                for issue in issues {
                    println!("[{}] {}", issue.kind, issue.detail);
                }
            }
        }
    }
    Ok(())
}

fn print_entity(entity: &Entity) {
    println!("id:          {}", entity.id);
    println!("name:        {}", entity.name);
    println!("type:        {}", entity.entity_type);
    if let Some(description) = &entity.description {
        println!("description: {description}");
    }
    if !entity.aliases.is_empty() {
        println!("aliases:     {}", entity.aliases.join(", "));
    }
    println!("created:     {}", entity.created_at);
    println!("updated:     {}", entity.updated_at);
}

fn parse_profile(value: &str) -> Result<ContextProfile> {
    match value.trim().to_lowercase().as_str() {
        "minimal" => Ok(ContextProfile::Minimal),
        "balanced" => Ok(ContextProfile::Balanced),
        "comprehensive" => Ok(ContextProfile::Comprehensive),
        other => {
            bail!("unknown context profile `{other}` (expected minimal, balanced or comprehensive)")
        }
    }
}

fn read_content(content: Option<String>, file: Option<PathBuf>) -> Result<String> {
    match (content, file) {
        (Some(content), None) => Ok(content),
        (None, Some(path)) => {
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
        }
        (None, None) => bail!("provide content as an argument or with --content-file"),
        (Some(_), Some(_)) => bail!("content and --content-file are mutually exclusive"),
    }
}

fn print_memory_line(memory: &Memory) {
    let archived = if memory.archived_at.is_some() {
        "  [archived]"
    } else {
        ""
    };
    println!(
        "{}  [{}]  r{}{}  {}",
        memory.id,
        memory.kind,
        memory.revision,
        archived,
        truncate(&memory.content, 70)
    );
}

fn print_memory_summary(memory: &Memory) {
    println!("id:           {}", memory.id);
    println!("kind:         {}", memory.kind);
    println!("content:      {}", memory.content);
    if let Some(abstraction) = &memory.abstraction {
        println!("abstraction:  {abstraction}");
    }
    println!("confidence:   {}", memory.confidence);
    println!("verification: {}", memory.verification);
    println!("importance:   {}", memory.importance);
    if !memory.cue_anchors.is_empty() {
        println!("cues:         {}", memory.cue_anchors.join(", "));
    }
    if !memory.tags.is_empty() {
        println!("tags:         {}", memory.tags.join(", "));
    }
    if let Some(from) = &memory.valid_from {
        println!("valid from:   {from}");
    }
    if let Some(to) = &memory.valid_to {
        println!("valid to:     {to}");
    }
    if let Some(archived) = &memory.archived_at {
        println!("archived:     {archived}");
    }
    println!("revision:     {}", memory.revision);
    println!("created:      {}", memory.created_at);
    println!("updated:      {}", memory.updated_at);
}

fn print_json<T: serde::Serialize + ?Sized>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

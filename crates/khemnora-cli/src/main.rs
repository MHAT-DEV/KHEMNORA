use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use khemnora_core::{
    analyze_contradictions, consolidate_memories, extract_memories, provider_from_config,
    suggest_relationships, summarize_memory, Config, ContextProfile, ContextRequest, EmbeddingPlan,
    EmbeddingProvider, Entity, EvaluationCase, HandoffRequest, HeuristicTokenizer, LoadedEmbedder,
    Memory, MemoryFilter, MemoryKind, MemoryPatch, NewDocument, NewEntity, NewMemory,
    NewRelationship, RetrievalQuery, SearchMode, Store, VerificationStatus,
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
    /// Show, verify, checkpoint or export the audit log
    Audit {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Verify the hash chain and the signed checkpoint
        #[arg(long)]
        verify: bool,
        /// Sign a checkpoint of the current audit head
        #[arg(long)]
        checkpoint: bool,
        /// Export the full chain as JSON Lines
        #[arg(long)]
        export: Option<PathBuf>,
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
        /// Force ANN candidate generation when an index exists
        #[arg(long, conflicts_with = "no_ann")]
        ann: bool,
        /// Force the exact dense scan
        #[arg(long)]
        no_ann: bool,
        /// Relevance channels: hybrid, lexical or semantic
        #[arg(long, default_value = "hybrid")]
        mode: String,
        /// Drop dense matches below this cosine similarity (0.0 - 1.0)
        #[arg(long)]
        min_similarity: Option<f64>,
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
    /// Vault encryption, key lifecycle and migration
    #[command(subcommand)]
    Vault(VaultCommand),
    /// MCP client identities, credentials and capabilities
    #[command(subcommand)]
    Auth(AuthCommand),
    /// Approximate nearest-neighbor index lifecycle
    #[command(subcommand)]
    Ann(AnnCommand),
    /// Local embedding provider, model files and vector rebuilds
    #[command(subcommand)]
    Embeddings(EmbeddingsCommand),
    /// Knowledge intelligence: claims, integrity, provenance and consolidation
    #[command(subcommand)]
    Knowledge(KnowledgeCommand),
}

#[derive(Subcommand)]
enum KnowledgeCommand {
    /// Claims and their evidence
    #[command(subcommand)]
    Claim(KnowledgeClaimCommand),
    /// Entities, aliases and merges
    #[command(subcommand)]
    Entity(KnowledgeEntityCommand),
    /// Memory consolidation previews and proposals
    #[command(subcommand)]
    Consolidate(KnowledgeConsolidateCommand),
    /// Proposal review, application and reversal
    #[command(subcommand)]
    Proposal(KnowledgeProposalCommand),
    /// Bounded background jobs
    #[command(subcommand)]
    Job(KnowledgeJobCommand),
    /// Scan for duplicate, near-duplicate and claim relation candidates
    Scan {
        #[arg(long, default_value_t = 0.5)]
        near_threshold: f64,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// Persist candidates as reviewed-later knowledge relations
        #[arg(long)]
        persist: bool,
    },
    /// List knowledge relations
    Relations {
        /// memory, claim or entity
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, requires = "kind")]
        id: Option<String>,
        #[arg(long)]
        relation: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Confirm or reject a candidate relation
    Review {
        id: String,
        #[arg(long, conflicts_with = "reject")]
        confirm: bool,
        #[arg(long)]
        reject: bool,
    },
}

#[derive(Subcommand)]
enum KnowledgeClaimCommand {
    /// Record a claim (existing claims are never rewritten)
    Add {
        subject: String,
        predicate: String,
        object: String,
        #[arg(long)]
        memory: Option<String>,
        #[arg(long)]
        subject_entity: Option<String>,
        #[arg(long)]
        object_entity: Option<String>,
        #[arg(long)]
        number: Option<f64>,
        #[arg(long)]
        unit: Option<String>,
        #[arg(long, default_value_t = 1)]
        polarity: i8,
        /// Scope as a JSON object
        #[arg(long)]
        scope: Option<String>,
        #[arg(long)]
        valid_from: Option<String>,
        #[arg(long)]
        valid_to: Option<String>,
        #[arg(long)]
        confidence: Option<f64>,
    },
    /// List claims for a memory or subject
    List {
        #[arg(long)]
        memory: Option<String>,
        #[arg(long)]
        subject: Option<String>,
        /// RFC 3339 instant; requires --subject
        #[arg(long, requires = "subject")]
        at: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show one claim with evidence and confidence
    Show { id: String },
    /// Close a claim as replaced by a reviewed correction
    Supersede {
        old: String,
        new: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Withdraw a claim without a replacement
    Retract {
        id: String,
        #[arg(long)]
        reason: String,
    },
    /// Attach evidence to a claim
    Evidence {
        claim: String,
        #[arg(long)]
        document: Option<String>,
        #[arg(long)]
        memory_source: Option<i64>,
        #[arg(long)]
        locator: Option<String>,
        #[arg(long)]
        quote: Option<String>,
    },
    /// Record explicit reliability for a source
    Reliability {
        source: String,
        #[arg(long)]
        value: f64,
        #[arg(long)]
        basis: String,
        #[arg(long, default_value_t = 0)]
        evidence: i64,
    },
}

#[derive(Subcommand)]
enum KnowledgeEntityCommand {
    /// Resolve an entity name with explanations
    Resolve {
        name: String,
        #[arg(long = "type")]
        entity_type: Option<String>,
    },
    /// Add a multilingual alias to an entity
    AliasAdd {
        entity: String,
        alias: String,
        #[arg(long, default_value = "alias")]
        kind: String,
        #[arg(long)]
        language: Option<String>,
        #[arg(long, default_value_t = 0.5)]
        confidence: f64,
        #[arg(long)]
        memory: Option<String>,
    },
    /// Preview an entity merge
    MergePreview { source: String, target: String },
    /// Propose an entity merge (nothing changes)
    MergePropose {
        source: String,
        target: String,
        #[arg(long)]
        rationale: Option<String>,
    },
}

#[derive(Subcommand)]
enum KnowledgeConsolidateCommand {
    /// Preview a memory consolidation
    Preview {
        target: String,
        #[arg(required = true)]
        members: Vec<String>,
    },
    /// Propose a memory consolidation (nothing changes)
    Propose {
        target: String,
        #[arg(required = true)]
        members: Vec<String>,
        #[arg(long)]
        rationale: Option<String>,
    },
}

#[derive(Subcommand)]
enum KnowledgeProposalCommand {
    /// Approve or reject a proposal
    Review {
        id: String,
        #[arg(long, conflicts_with = "reject")]
        approve: bool,
        #[arg(long)]
        reject: bool,
    },
    /// Apply an approved proposal
    Apply { id: String },
    /// Revert an applied proposal
    Revert { id: String },
    /// Show recorded apply/revert steps for a proposal
    History { id: String },
    /// List consolidation proposals
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum KnowledgeJobCommand {
    /// Create a bounded knowledge job
    Create {
        /// integrity_scan or consolidation
        #[arg(long, default_value = "integrity_scan")]
        kind: String,
        #[arg(long, default_value_t = 50)]
        batch_size: usize,
        #[arg(long)]
        max_batches: Option<usize>,
    },
    /// Run or resume a knowledge job
    Run {
        id: String,
        #[arg(long)]
        max_batches: Option<usize>,
    },
    /// Cancel a knowledge job
    Cancel { id: String },
    /// List knowledge jobs
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum AnnCommand {
    /// Show index presence, model, size, staleness and consistency
    Status,
    /// Build the index if none exists
    Build,
    /// Retrain and atomically replace the index
    Rebuild,
    /// Verify metadata, assignments and sampled nearest lists
    Verify,
    /// Change how many centroid lists a query probes
    Configure {
        #[arg(long)]
        nprobe: usize,
    },
    /// Drop the derived index (memories are untouched)
    Drop {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum EmbeddingsCommand {
    /// Show the active provider, model file, stored models and pending work
    Status,
    /// List curated models and the model files installed in this vault
    Models,
    /// Select a model and embed the vault with it
    Init {
        /// Registry name (for example multilingual-e5-small) or a GGUF path
        model: Option<String>,
        /// GGUF file to install (alternative to passing a path as MODEL)
        #[arg(long)]
        path: Option<PathBuf>,
        /// Save the choice but do not embed existing memories yet
        #[arg(long)]
        no_index: bool,
        /// Re-embed every memory even when the content hash is unchanged
        #[arg(long)]
        rebuild: bool,
    },
    /// Download a model file into the vault
    Pull {
        /// Registry name or URL
        model: String,
        /// Explicit download URL
        #[arg(long)]
        url: Option<String>,
    },
    /// Re-embed every memory with the active model
    Rebuild,
    /// Delete vectors produced by models other than the active one
    Prune {
        /// Confirm deleting the rollback vectors
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum VaultCommand {
    /// Show encryption state, envelope and checkpoint presence
    Status,
    /// Encrypt an existing plaintext vault (keeps the original and a backup)
    Encrypt {
        /// Confirm creating an encrypted vault and printing a recovery key
        #[arg(long)]
        yes: bool,
    },
    /// Decrypt the vault back to a plaintext database (dangerous)
    Decrypt {
        /// Confirm removing encryption at rest
        #[arg(long)]
        yes: bool,
    },
    /// Recover from an interrupted encryption migration
    Recover,
    /// Rotate the master key stored in the OS credential store
    Rotate {
        /// Also issue a new recovery key and print it once
        #[arg(long)]
        new_recovery: bool,
    },
    /// Verify the database and the audit chain
    Verify,
}

#[derive(Subcommand)]
enum AuthCommand {
    /// Manage MCP clients
    #[command(subcommand)]
    Client(AuthClientCommand),
}

#[derive(Subcommand)]
enum AuthClientCommand {
    /// Register a client and print its token once
    Create {
        #[arg(long)]
        name: String,
        /// Comma-separated capabilities: read,search,create,update,delete,admin
        #[arg(long, value_delimiter = ',')]
        capabilities: Vec<String>,
        /// RFC 3339 expiry instant
        #[arg(long)]
        expires_at: Option<String>,
        /// Restrict the client to one task identity
        #[arg(long)]
        task_scope: Option<String>,
    },
    /// List clients (never prints tokens)
    List,
    /// Replace a client token; the old token stops working immediately
    Rotate { client: String },
    /// Revoke a client; open sessions lose access on their next operation
    Revoke {
        client: String,
        #[arg(long)]
        yes: bool,
    },
    /// Replace a client's capability grants
    Grant {
        client: String,
        #[arg(long, value_delimiter = ',', required = true)]
        capabilities: Vec<String>,
    },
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
            let key = unlock_if_encrypted(config)
                .ok()
                .flatten()
                .map(|vault| vault.db_key());
            let (info, database_error) = inspect_database_maybe(&database, key.as_deref());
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
            let vault = unlock_if_encrypted(config)?;
            let key = vault.as_ref().map(|vault| vault.db_key());
            let info = khemnora_core::backup::inspect_database_with_key(path, key.as_deref())?;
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
            let vault = unlock_if_encrypted(config)?;
            let key = vault.as_ref().map(|vault| vault.db_key());
            let outcome = match key.as_deref() {
                Some(key) => {
                    khemnora_core::backup::restore_database_with_key(&database, path, key)?
                }
                None => khemnora_core::backup::restore_database(&database, path)?,
            };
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
            let key = unlock_if_encrypted(config)
                .ok()
                .flatten()
                .map(|vault| vault.db_key());
            let (info, database_error) = inspect_database_maybe(&database, key.as_deref());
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
                "encrypted": khemnora_core::vault::database_is_encrypted(&database).unwrap_or(false),
                "key_envelope": khemnora_core::vault::VaultKeyEnvelope::exists(vault_dir),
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

fn inspect_database_maybe(
    path: &Path,
    key: Option<&[u8; 32]>,
) -> (Option<khemnora_core::backup::DatabaseInfo>, Option<String>) {
    if !path.exists() {
        return (
            None,
            Some(format!("database not found: {}", path.display())),
        );
    }
    match khemnora_core::backup::inspect_database_with_key(path, key) {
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
    let mut config = Config::load(cli.vault.clone())?;

    if matches!(cli.command, Command::Init) {
        initialize_vault(&config, cli.json)?;
        return Ok(());
    }

    if let Command::Vault(action) = &cli.command {
        return run_vault(&config, action, cli.json);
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
        let vault = unlock_if_encrypted(&config)?;
        let key = vault.as_ref().map(|vault| vault.db_key());
        let outcome = match key.as_deref() {
            Some(key) => khemnora_core::backup::restore_database_with_key(
                &config.database_path(),
                from,
                key,
            )?,
            None => khemnora_core::backup::restore_database(&config.database_path(), from)?,
        };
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
            if vault.is_some() {
                println!(
                    "note: the restored audit history may be older than the signed checkpoint; run `khem audit --verify`."
                );
            }
        }
        // Record the recovery in the restored vault's own audit history. The
        // external checkpoint is deliberately not refreshed: its head is the
        // evidence that the restore went back in time.
        let (restored_store, _) = open_vault_session(&config)?;
        restored_store.append_audit(
            "cli",
            "vault.restored",
            "vault",
            None,
            serde_json::json!({ "source": from }),
        )?;
        return Ok(());
    }

    if !config.is_initialized() {
        bail!(
            "vault not initialized at {}.\nRun `khem init` first.",
            config.vault_dir.display()
        );
    }

    let (mut store, vault) = open_vault_session(&config)?;
    // Apply pending migrations so upgrades keep working. Idempotent.
    store.migrate()?;
    let actor = config.default_actor.clone();

    match cli.command {
        Command::Init => unreachable!("handled above"),
        Command::Restore { .. } => unreachable!("handled above"),
        Command::Recovery(_) => unreachable!("handled above"),
        Command::Vault(_) => unreachable!("handled above"),
        Command::Auth(cmd) => run_auth(&mut store, cmd, &actor, cli.json)?,
        Command::Ann(cmd) => run_ann(&mut store, cmd, &config, cli.json)?,
        Command::Embeddings(cmd) => run_embeddings(&mut store, cmd, &mut config, cli.json)?,
        Command::Knowledge(cmd) => run_knowledge(&mut store, cmd, &actor, cli.json)?,
        Command::Config => {
            let embedding = EmbeddingPlan::resolve(&config);
            let info = serde_json::json!({
                "vault": &config.vault_dir,
                "database": config.database_path(),
                "actor": actor,
                "schema_version": store.schema_version()?,
                "ai": &config.ai,
                "embedding": embedding,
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
                println!(
                    "embed:    {} ({}){}",
                    embedding.model,
                    embedding.provider.as_str(),
                    embedding
                        .model_path
                        .as_ref()
                        .map(|path| format!(" at {}", path.display()))
                        .unwrap_or_default()
                );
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
            store.verify_backup(&to)?;
            if cli.json {
                print_json(&serde_json::json!({
                    "path": to,
                    "bytes": bytes,
                    "encrypted": store.is_encrypted(),
                }))?;
            } else {
                println!(
                    "backup: {} ({} bytes, verified{})",
                    to.display(),
                    bytes,
                    if store.is_encrypted() {
                        ", encrypted"
                    } else {
                        ", plaintext"
                    }
                );
            }
        }
        Command::Audit {
            limit,
            verify,
            checkpoint,
            export,
        } => {
            let checkpoint_path = khemnora_core::audit::checkpoint_path(&config.vault_dir);
            let audit_key = vault.as_ref().map(|vault| vault.audit_key());
            let mut handled = false;

            if let Some(path) = export {
                let mut file = fs::File::create(&path)?;
                let count = store.export_audit(&mut file)?;
                handled = true;
                if cli.json {
                    print_json(&serde_json::json!({ "path": path, "records": count }))?;
                } else {
                    println!("exported {count} audit records to {}", path.display());
                }
            }

            if checkpoint {
                let key = audit_key.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "a protected audit checkpoint requires an encrypted vault; this vault has no key envelope"
                    )
                })?;
                // Never replace a witness that disagrees with the chain: it is
                // the evidence of a rewrite or truncation.
                if checkpoint_path.is_file() {
                    let report = store.verify_audit(Some(&checkpoint_path), Some(key))?;
                    if !report.ok
                        || !matches!(
                            report.checkpoint,
                            khemnora_core::CheckpointState::Verified { .. }
                                | khemnora_core::CheckpointState::Behind { .. }
                        )
                    {
                        bail!(
                            "refusing to overwrite the audit checkpoint ({:?}): {}",
                            report.checkpoint,
                            report
                                .problem
                                .unwrap_or_else(|| "the chain does not match".to_string())
                        );
                    }
                }
                let saved = store.write_audit_checkpoint(key, &checkpoint_path)?;
                handled = true;
                if cli.json {
                    print_json(&saved)?;
                } else {
                    println!("checkpoint: seq {} {}", saved.seq, saved.head_hash);
                }
            }

            if verify {
                let report = store.verify_audit(Some(&checkpoint_path), audit_key.as_deref())?;
                handled = true;
                if cli.json {
                    print_json(&serde_json::json!({
                        "ok": report.ok,
                        "entries": report.entries,
                        "head_hash": report.head_hash,
                        "problem": report.problem,
                        "checkpoint": format!("{:?}", report.checkpoint),
                    }))?;
                } else {
                    println!("audit chain: {} entries", report.entries);
                    println!("head:         {}", report.head_hash);
                    println!("checkpoint:   {:?}", report.checkpoint);
                    match &report.problem {
                        Some(problem) => println!("problem:      {problem}"),
                        None => println!("problem:      none"),
                    }
                }
                if !report.ok {
                    bail!(
                        "audit verification failed: {}",
                        report
                            .problem
                            .clone()
                            .unwrap_or_else(|| format!("checkpoint {:?}", report.checkpoint))
                    );
                }
            }

            if !handled {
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
        }
        Command::Index { rebuild } => {
            let loaded = load_embedder(&config);
            let embedder = loaded.as_ref();
            let report = if rebuild {
                store.rebuild_index(embedder)?
            } else {
                store.reindex(embedder)?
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
            ann,
            no_ann,
            mode,
            min_similarity,
        } => {
            let (plan, loaded) = load_embedder_with_plan(&config);
            let embedder = loaded.as_ref();
            // ANN is opt-in until its measured cost beats the bounded exact path.
            let use_ann = ann && !no_ann;
            // Keep the derived index fresh; indexing is incremental.
            store.reindex(embedder)?;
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
                use_ann,
                mode: SearchMode::parse(&mode)
                    .ok_or_else(|| anyhow::anyhow!("unknown search mode `{mode}`"))?,
                min_similarity: min_similarity
                    .or(Some(plan.min_similarity).filter(|value| *value > 0.0)),
            };
            let result = store.hybrid_search(&retrieval_query, embedder)?;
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
            let loaded = load_embedder(&config);
            let embedder = loaded.as_ref();
            let tokenizer = HeuristicTokenizer;
            // Keep the derived index fresh before assembling.
            store.reindex(embedder)?;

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

            let context = store.assemble_context(&request, &tokenizer, embedder)?;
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
            let loaded = load_embedder(&config);
            let embedder = loaded.as_ref();
            let tokenizer = HeuristicTokenizer;
            store.reindex(embedder)?;

            let mut request = HandoffRequest::new(task).with_budget(budget);
            request.max_items = max_items;
            if let Some(query) = query {
                request.query = RetrievalQuery::for_text(query);
            }
            let package = store.build_handoff(&request, &tokenizer, embedder)?;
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
            let loaded = load_embedder(&config);
            let embedder = loaded.as_ref();
            let tokenizer = HeuristicTokenizer;
            store.reindex(embedder)?;

            let case = EvaluationCase::new(&task, RetrievalQuery::for_text(&task), relevant);
            let report = store.evaluate_context_strategies(&case, budget, &tokenizer, embedder)?;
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
            let loaded = load_embedder(&config);
            match mcp_token()? {
                Some(token) => {
                    let principal = match khemnora_core::auth::authenticate(&store, &token) {
                        Ok(principal) => principal,
                        Err(error) => {
                            let _ = store.append_audit(
                                "mcp:unauthenticated",
                                "security.authentication_failed",
                                "mcp_session",
                                None,
                                serde_json::json!({}),
                            );
                            return Err(error.into());
                        }
                    };
                    store.append_audit_attributed(
                        &principal.actor(),
                        "mcp.session_started",
                        "mcp_session",
                        Some(&principal.session_id),
                        serde_json::json!({
                            "task_id": principal.task_id,
                            "capabilities": principal.capabilities.granted(),
                        }),
                        &principal.attribution(),
                    )?;
                    khemnora_core::mcp::serve_stdio_authenticated(
                        store,
                        principal,
                        permissions,
                        loaded.embedder,
                    )?;
                }
                None => {
                    let legacy = std::env::var("KHEMNORA_MCP_LEGACY_ALLOW_ALL")
                        .map(|value| value == "1")
                        .unwrap_or(false);
                    if !legacy {
                        bail!(
                            "MCP authentication is required.\n\
                             Create a client with `khem auth client create --name <name> --capabilities read,search` \
                             and pass its token in KHEMNORA_MCP_TOKEN (or KHEMNORA_MCP_TOKEN_FILE).\n\
                             KHEMNORA_MCP_LEGACY_ALLOW_ALL=1 is a deliberate, unaudited legacy opt-in."
                        );
                    }
                    store.append_audit(
                        "mcp:legacy",
                        "mcp.session_started",
                        "mcp_session",
                        None,
                        serde_json::json!({ "legacy_allow_all": true }),
                    )?;
                    khemnora_core::mcp::serve_stdio_with_permissions(
                        store,
                        permissions,
                        loaded.embedder,
                    )?;
                }
            }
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

fn initialize_vault(config: &Config, json: bool) -> Result<()> {
    let database = config.database_path();
    if database.is_file() {
        let (mut store, _vault) = open_vault_session(config)?;
        let outcome = store.migrate()?;
        let encrypted = store.is_encrypted();
        if json {
            print_json(&serde_json::json!({
                "vault": config.vault_dir,
                "database": database,
                "applied_migrations": outcome.applied,
                "schema_version": outcome.current_version,
                "encrypted": encrypted,
            }))?;
        } else {
            println!("vault:     {}", config.vault_dir.display());
            println!("database:  {}", database.display());
            println!("schema:    v{}", outcome.current_version);
            println!(
                "encryption: {}",
                if encrypted { "encrypted" } else { "plaintext" }
            );
            println!("status:    already initialized");
            if !encrypted {
                println!("hint:      run `khem vault encrypt --yes` to encrypt this vault");
            }
        }
        return Ok(());
    }

    if khemnora_core::vault::VaultKeyEnvelope::exists(&config.vault_dir)
        || khemnora_core::vault::VaultKeyEnvelope::pending_path(&config.vault_dir).exists()
    {
        bail!(
            "key material exists at {} but the database is missing; restore a backup or run `khem vault recover`",
            config.vault_dir.display()
        );
    }
    config.save()?;
    let created = khemnora_core::vault::Vault::create(&config.vault_dir)?;
    let mut store = created.vault.open_store(&database)?;
    let outcome = store.migrate()?;
    if json {
        print_json(&serde_json::json!({
            "vault": config.vault_dir,
            "database": database,
            "applied_migrations": outcome.applied,
            "schema_version": outcome.current_version,
            "encrypted": true,
            "recovery_key": created.recovery_key,
        }))?;
    } else {
        println!("vault:     {}", config.vault_dir.display());
        println!("database:  {}", database.display());
        println!("schema:    v{}", outcome.current_version);
        println!("encryption: encrypted (SQLCipher-compatible, SQLite3 Multiple Ciphers)");
        println!("status:    initialized");
        println!();
        println!("RECOVERY KEY (shown once, not stored):");
        println!("  {}", created.recovery_key);
        println!();
        println!(
            "Store it in a password manager. Losing both the OS credential and this key loses the vault."
        );
    }
    Ok(())
}

/// Unlock a vault, falling back to an interactive recovery-key prompt when
/// the OS credential store has no usable entry.
fn unlock_vault(config: &Config) -> Result<khemnora_core::vault::Vault> {
    use khemnora_core::vault::Vault;

    let directory = &config.vault_dir;
    match Vault::unlock(directory) {
        Ok(vault) => Ok(vault),
        Err(error) => {
            if !std::io::stdin().is_terminal() {
                return Err(error.into());
            }
            eprintln!("{error}");
            let entered = rpassword::prompt_password("Recovery key (leave empty to abort): ")?;
            if entered.trim().is_empty() {
                return Err(error.into());
            }
            let key = khemnora_core::vault::VaultSecret::from_hex(&entered)?;
            Ok(Vault::open_with_recovery(directory, &key)?)
        }
    }
}

/// Unlock the configured vault when it has a key envelope.
fn unlock_if_encrypted(config: &Config) -> Result<Option<khemnora_core::vault::Vault>> {
    if khemnora_core::vault::VaultKeyEnvelope::exists(&config.vault_dir) {
        Ok(Some(unlock_vault(config)?))
    } else {
        Ok(None)
    }
}

/// Open the store and, when encrypted, the unlocked vault.
fn open_vault_session(config: &Config) -> Result<(Store, Option<khemnora_core::vault::Vault>)> {
    let database = config.database_path();
    let envelope = khemnora_core::vault::VaultKeyEnvelope::exists(&config.vault_dir);
    let pending = khemnora_core::vault::VaultKeyEnvelope::pending_path(&config.vault_dir).exists();
    if pending && !envelope {
        bail!("an interrupted encryption migration was found; run `khem vault recover`");
    }
    if envelope {
        if !database.is_file() {
            bail!(
                "key material exists but the database {} is missing; restore a backup or run `khem vault recover`",
                database.display()
            );
        }
        if !khemnora_core::vault::database_is_encrypted(&database)? {
            bail!(
                "a key envelope exists but the database is plaintext; run `khem vault recover` or inspect the vault before removing anything"
            );
        }
        let vault = unlock_vault(config)?;
        let store = vault.open_store(&database)?;
        return Ok((store, Some(vault)));
    }
    if khemnora_core::vault::database_is_encrypted(&database)? {
        bail!(
            "vault database {} is encrypted but {} is missing",
            database.display(),
            khemnora_core::vault::VaultKeyEnvelope::path(&config.vault_dir).display()
        );
    }
    Ok((Store::open(&database)?, None))
}

/// Read an MCP token from the environment or a token file. Never from argv.
fn mcp_token() -> Result<Option<String>> {
    if let Ok(value) = std::env::var(khemnora_core::MCP_TOKEN_ENV) {
        let value = value.trim();
        if !value.is_empty() {
            return Ok(Some(value.to_string()));
        }
    }
    if let Ok(path) = std::env::var(khemnora_core::MCP_TOKEN_FILE_ENV) {
        let path = PathBuf::from(&path);
        let text = fs::read_to_string(&path)
            .with_context(|| format!("cannot read MCP token file {}", path.display()))?;
        let token = text.trim();
        if token.is_empty() {
            bail!("MCP token file {} is empty", path.display());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path)?.permissions().mode();
            if mode & 0o077 != 0 {
                bail!(
                    "MCP token file {} is accessible by other users (mode {:o}); restrict it to 600",
                    path.display(),
                    mode & 0o777
                );
            }
        }
        return Ok(Some(token.to_string()));
    }
    Ok(None)
}

fn run_vault(config: &Config, action: &VaultCommand, json: bool) -> Result<()> {
    use khemnora_core::vault::{self, Vault, VaultKeyEnvelope};

    let directory = &config.vault_dir;
    let database = config.database_path();
    if matches!(
        action,
        VaultCommand::Rotate { .. } | VaultCommand::Verify | VaultCommand::Decrypt { .. }
    ) && !database.is_file()
    {
        bail!(
            "vault database {} is missing; restore a backup instead of creating an empty vault",
            database.display()
        );
    }
    match action {
        VaultCommand::Status => {
            let status = vault::status(directory)?;
            if json {
                print_json(&serde_json::json!({
                    "vault": directory,
                    "database_exists": status.database_exists,
                    "database_encrypted": status.database_encrypted,
                    "key_envelope": status.envelope_exists,
                    "pending_key_envelope": status.pending_envelope_exists,
                    "audit_checkpoint": status.checkpoint_exists,
                }))?;
            } else {
                println!("vault:            {}", directory.display());
                println!("database:         {}", database.display());
                println!(
                    "database present: {}",
                    if status.database_exists { "yes" } else { "no" }
                );
                println!(
                    "encryption:       {}",
                    if status.database_encrypted {
                        "encrypted"
                    } else {
                        "plaintext"
                    }
                );
                println!(
                    "key envelope:     {}",
                    if status.envelope_exists {
                        "present"
                    } else {
                        "missing"
                    }
                );
                if status.pending_envelope_exists {
                    println!("pending envelope: present (interrupted migration?)");
                    println!("action:           run `khem vault recover`");
                }
                println!(
                    "audit checkpoint: {}",
                    if status.checkpoint_exists {
                        "present"
                    } else {
                        "missing"
                    }
                );
            }
        }
        VaultCommand::Encrypt { yes } => {
            if !*yes {
                bail!(
                    "encrypting the vault at {} changes how it is opened.\n\
                     A recovery key will be printed once and a plaintext pre-encryption backup is kept.\n\
                     Re-run with `--yes` to confirm.",
                    directory.display()
                );
            }
            if VaultKeyEnvelope::exists(directory) {
                bail!("vault already has a key envelope; nothing to encrypt");
            }
            let outcome = vault::encrypt_existing_vault(directory, None)?;
            let vault = Vault::unlock(directory)?;
            let store = vault.open_store(&database)?;
            store.append_audit(
                "cli",
                "vault.encrypted",
                "vault",
                None,
                serde_json::json!({
                    "preserved": outcome.preserved,
                    "backup": outcome.backup,
                }),
            )?;
            if json {
                print_json(&serde_json::json!({
                    "database": outcome.database,
                    "preserved": outcome.preserved,
                    "backup": outcome.backup,
                    "schema_version": outcome.schema_version,
                    "recovery_key": outcome.recovery_key,
                }))?;
            } else {
                println!("encrypted: {}", outcome.database.display());
                println!("original:  {} (kept)", outcome.preserved.display());
                println!("backup:    {} (plaintext, kept)", outcome.backup.display());
                println!();
                println!("RECOVERY KEY (shown once, not stored):");
                println!("  {}", outcome.recovery_key);
                println!();
                println!("Remove the plaintext backup only after verifying the encrypted vault.");
            }
        }
        VaultCommand::Decrypt { yes } => {
            if !*yes {
                bail!(
                    "decrypting the vault at {} removes encryption at rest and keeps an encrypted copy.\n\
                     Anyone with file access can then read all knowledge.\n\
                     Re-run with `--yes` to confirm.",
                    directory.display()
                );
            }
            let vault = Vault::unlock(directory)?;
            let outcome = vault::decrypt_vault(&vault, directory)?;
            if json {
                print_json(&serde_json::json!({
                    "database": outcome.database,
                    "preserved": outcome.preserved,
                    "retired_envelope": outcome.retired_envelope,
                    "schema_version": outcome.schema_version,
                }))?;
            } else {
                println!("decrypted: {}", outcome.database.display());
                println!("encrypted copy: {}", outcome.preserved.display());
                println!("retired envelope: {}", outcome.retired_envelope.display());
                println!("warning: the vault is now plaintext at rest.");
            }
        }
        VaultCommand::Recover => {
            let result = vault::recover_interrupted(directory)?;
            if json {
                print_json(&serde_json::json!({ "recovery": format!("{result:?}") }))?;
            } else {
                match result {
                    vault::VaultRecovery::NothingToDo => println!("nothing to recover"),
                    vault::VaultRecovery::RestoredOriginal { preserved } => println!(
                        "restored the preserved original vault (was {})",
                        preserved.display()
                    ),
                    vault::VaultRecovery::CompletedEncryption => {
                        println!("completed an interrupted encryption migration")
                    }
                    vault::VaultRecovery::RetiredPendingEnvelope => {
                        println!("retired a pending key envelope; the vault stays plaintext")
                    }
                    vault::VaultRecovery::NeedsAttention { detail } => {
                        bail!("manual recovery needed: {detail}")
                    }
                }
            }
        }
        VaultCommand::Rotate { new_recovery } => {
            let mut vault = Vault::unlock(directory)?;
            let store = vault.open_store(&database)?;
            vault.rotate_master()?;
            let recovery = if *new_recovery {
                Some(vault.rotate_recovery()?)
            } else {
                None
            };
            store.append_audit(
                "cli",
                "security.master_key_rotated",
                "vault",
                None,
                serde_json::json!({ "new_recovery_key": recovery.is_some() }),
            )?;
            if json {
                print_json(&serde_json::json!({
                    "rotated": true,
                    "new_recovery_key": recovery,
                }))?;
            } else {
                println!("master key rotated; the previous master key no longer unlocks the vault");
                if let Some(recovery) = recovery {
                    println!();
                    println!("NEW RECOVERY KEY (shown once):");
                    println!("  {recovery}");
                    println!("The previous recovery key no longer works.");
                }
            }
        }
        VaultCommand::Verify => {
            let vault = Vault::unlock(directory)?;
            let store = vault.open_store(&database)?;
            let quick = store.quick_check()?;
            let report = store.verify_audit(
                Some(&khemnora_core::audit::checkpoint_path(directory)),
                Some(&vault.audit_key()),
            )?;
            if json {
                print_json(&serde_json::json!({
                    "database_ok": quick == "ok",
                    "audit_ok": report.ok,
                    "audit_entries": report.entries,
                    "audit_problem": report.problem,
                    "checkpoint": format!("{:?}", report.checkpoint),
                }))?;
            } else {
                println!("database: {}", quick);
                println!("audit:    {} entries", report.entries);
                println!("checkpoint: {:?}", report.checkpoint);
                if let Some(problem) = &report.problem {
                    println!("problem:  {problem}");
                }
            }
            if quick != "ok" || !report.ok {
                bail!("vault verification failed");
            }
        }
    }
    Ok(())
}

fn run_ann(store: &mut Store, command: AnnCommand, config: &Config, json: bool) -> Result<()> {
    let loaded = load_embedder(config);
    let embedder = loaded.as_ref();
    match command {
        AnnCommand::Status => {
            let status = store.ann_status(embedder)?;
            if json {
                print_json(&status)?;
            } else {
                match &status.meta {
                    Some(meta) => {
                        println!(
                            "ANN:        present (generation {}, model {}, {} dims, {} lists, nprobe {})",
                            meta.generation,
                            meta.model,
                            meta.dimensions,
                            meta.nlist,
                            meta.nprobe
                        );
                        println!(
                            "vectors:    {} of {} embeddings",
                            status.assigned, status.embeddings
                        );
                        println!("consistent: {}", status.consistent);
                        println!("stale:      {}", status.stale);
                    }
                    None => println!("ANN:        absent (exact search is used)"),
                }
                if let Some(problem) = &status.problem {
                    println!("problem:    {problem}");
                }
            }
        }
        AnnCommand::Build => {
            if store.ann_status(embedder)?.present {
                bail!("an ANN index already exists; use `khem ann rebuild`");
            }
            let report = store.rebuild_ann(embedder)?;
            if json {
                print_json(&report)?;
            } else if report.built {
                println!(
                    "built ANN: {} vectors, {} lists, nprobe {}, {} ms (generation {})",
                    report.vectors, report.nlist, report.nprobe, report.build_ms, report.generation
                );
            } else {
                println!(
                    "ANN not built: {}",
                    report
                        .reason
                        .unwrap_or_else(|| "no reason recorded".to_string())
                );
            }
        }
        AnnCommand::Rebuild => {
            let report = store.rebuild_ann(embedder)?;
            if json {
                print_json(&report)?;
            } else if report.built {
                println!(
                    "rebuilt ANN: {} vectors, {} lists, nprobe {}, {} ms (generation {})",
                    report.vectors, report.nlist, report.nprobe, report.build_ms, report.generation
                );
            } else {
                println!(
                    "ANN not built: {}",
                    report
                        .reason
                        .unwrap_or_else(|| "no reason recorded".to_string())
                );
            }
        }
        AnnCommand::Verify => {
            let verification = store.verify_ann(embedder)?;
            if json {
                print_json(&verification)?;
            } else {
                println!(
                    "ANN verify: ok={} sampled={} mismatched={}",
                    verification.ok, verification.sampled, verification.mismatched
                );
                if let Some(problem) = &verification.status.problem {
                    println!("problem:    {problem}");
                }
            }
            if !verification.ok {
                bail!("ANN verification failed");
            }
        }
        AnnCommand::Configure { nprobe } => {
            let meta = store.set_ann_nprobe(nprobe)?;
            if json {
                print_json(&meta)?;
            } else {
                println!("ANN nprobe: {} of {} lists", meta.nprobe, meta.nlist);
            }
        }
        AnnCommand::Drop { yes } => {
            if !yes {
                bail!(
                    "dropping the ANN index is reversible only by rebuilding it.\nRe-run with `--yes` to confirm."
                );
            }
            store.drop_ann()?;
            if json {
                print_json(&serde_json::json!({ "dropped": true }))?;
            } else {
                println!("ANN index dropped; memories are untouched");
            }
        }
    }
    Ok(())
}

/// Resolve and load the configured embedder, reporting a fallback once.
fn load_embedder(config: &Config) -> LoadedEmbedder {
    load_embedder_with_plan(config).1
}

/// Same as [`load_embedder`], keeping the resolved plan for its settings.
fn load_embedder_with_plan(config: &Config) -> (EmbeddingPlan, LoadedEmbedder) {
    let plan = EmbeddingPlan::resolve(config);
    let loaded = plan.load();
    if let Some(reason) = &loaded.fallback {
        if plan.provider == EmbeddingProvider::Neural || plan.model_path.is_some() {
            eprintln!("embedding fallback: {reason}");
        }
    }
    (plan, loaded)
}

/// Download a model file with a compact progress line on stderr.
fn download_with_progress(url: &str, destination: &Path, quiet: bool) -> Result<PathBuf> {
    use khemnora_core::embedding_model::download_model;

    let mut last_reported = 0u64;
    let path = download_model(url, destination, &mut |done, total| {
        if quiet || done.saturating_sub(last_reported) < 16 * 1024 * 1024 {
            return;
        }
        last_reported = done;
        match total {
            Some(total) if total > 0 => {
                eprint!(
                    "\r  downloaded {:.1} / {:.1} MiB",
                    done as f64 / 1e6,
                    total as f64 / 1e6
                )
            }
            _ => eprint!("\r  downloaded {:.1} MiB", done as f64 / 1e6),
        }
    })?;
    if !quiet {
        eprintln!();
    }
    Ok(path)
}

fn run_embeddings(
    store: &mut Store,
    command: EmbeddingsCommand,
    config: &mut Config,
    json: bool,
) -> Result<()> {
    use khemnora_core::embedding_model::{
        configure_model, installed_model_details, known_model, models_dir, KNOWN_MODELS,
    };

    match command {
        EmbeddingsCommand::Status => {
            let plan = EmbeddingPlan::resolve(config);
            let loaded = plan.load();
            let status = store.embedding_status(loaded.as_ref())?;
            let installed = installed_model_details(config, &plan);
            if json {
                print_json(&serde_json::json!({
                    "configured": plan,
                    "loaded": {
                        "provider": loaded.provider,
                        "model": loaded.as_ref().model_id(),
                        "dimensions": loaded.as_ref().dimensions(),
                        "fallback": loaded.fallback,
                    },
                    "index": status,
                    "installed": installed,
                    "models_dir": models_dir(config),
                }))?;
            } else {
                println!("provider:   {}", loaded.provider.as_str());
                println!("model:      {}", loaded.as_ref().model_id());
                println!("dimensions: {}", loaded.as_ref().dimensions());
                println!(
                    "file:       {}",
                    plan.model_path
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "(none)".to_string())
                );
                if let Some(reason) = &loaded.fallback {
                    println!("fallback:   {reason}");
                }
                println!(
                    "active:     {}",
                    status
                        .active_model
                        .as_deref()
                        .unwrap_or("(index not built)")
                );
                println!("changed:    {}", status.model_changed);
                println!(
                    "vectors:    {} embedded, {} pending, {} dirty of {} memories",
                    status.embedded, status.pending, status.dirty, status.memories
                );
                for stored in &status.stored_models {
                    println!(
                        "stored:     {} ({} dims, {} vectors)",
                        stored.model, stored.dimensions, stored.vectors
                    );
                }
                for model in &installed {
                    println!(
                        "installed:  {} ({} MiB{}){}",
                        model.path.display(),
                        model.bytes / (1024 * 1024),
                        model
                            .dimensions
                            .map(|dims| format!(", {dims} dims"))
                            .unwrap_or_default(),
                        if model.active { ", active" } else { "" }
                    );
                }
                println!("models dir: {}", models_dir(config).display());
            }
        }
        EmbeddingsCommand::Models => {
            let plan = EmbeddingPlan::resolve(config);
            let installed = installed_model_details(config, &plan);
            if json {
                print_json(&serde_json::json!({
                    "known": KNOWN_MODELS,
                    "installed": installed,
                    "models_dir": models_dir(config),
                }))?;
            } else {
                println!("curated models:");
                for spec in KNOWN_MODELS {
                    println!(
                        "  {:<26} {} dims  {:<12} {}",
                        spec.name, spec.dimensions, spec.license, spec.languages
                    );
                    println!("    {}", spec.notes);
                    if let Some(source) = spec.source {
                        println!("    download: {source}");
                    }
                }
                println!();
                println!("installed in {}:", models_dir(config).display());
                if installed.is_empty() {
                    println!("  (none)");
                }
                for model in installed {
                    println!(
                        "  {}  {} MiB{}",
                        model.path.display(),
                        model.bytes / (1024 * 1024),
                        if model.active { "  (active)" } else { "" }
                    );
                }
            }
        }
        EmbeddingsCommand::Init {
            model,
            path,
            no_index,
            rebuild,
        } => {
            let mut updated = config.clone();
            let source: PathBuf = match (path, model) {
                (Some(path), _) => path,
                (None, Some(model)) => {
                    let candidate = PathBuf::from(&model);
                    if candidate.is_file() {
                        candidate
                    } else {
                        let spec = known_model(&model);
                        let local = models_dir(config).join(
                            spec.map(|spec| spec.file.to_string())
                                .unwrap_or_else(|| format!("{model}.gguf")),
                        );
                        if local.is_file() {
                            local
                        } else if let Some(source) = spec.and_then(|spec| spec.source) {
                            println!("downloading {model} ...");
                            download_with_progress(source, &local, json)?
                        } else if spec.is_some() {
                            bail!(
                                "no download source is known for `{model}`.\n\
                                 Obtain a GGUF file and run `khem embeddings init --path <file>`."
                            );
                        } else {
                            bail!(
                                "`{model}` is not a GGUF file and is not a known model.\n\
                                 Run `khem embeddings models` to list curated models."
                            );
                        }
                    }
                }
                (None, None) => {
                    let installed = khemnora_core::embedding_model::installed_models(config);
                    match installed.first() {
                        Some(path) => path.clone(),
                        None => bail!(
                            "no model installed.\n\
                             Run `khem embeddings models` for the curated list, then \
                             `khem embeddings init --model <name>` or \
                             `khem embeddings init --path <file.gguf>`."
                        ),
                    }
                }
            };
            if !source.is_file() {
                bail!("model file not found: {}", source.display());
            }
            let spec = known_model(
                source
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .as_deref()
                    .unwrap_or(""),
            );
            configure_model(&mut updated, &source, spec)?;

            // Validate before persisting: a broken model must not become the
            // configured provider.
            let plan = EmbeddingPlan::resolve(&updated);
            let loaded = plan.load();
            if let Some(reason) = &loaded.fallback {
                bail!("model did not load: {reason}");
            }
            updated.save()?;
            *config = updated;
            if json {
                print_json(&serde_json::json!({
                    "provider": loaded.provider,
                    "model": loaded.as_ref().model_id(),
                    "dimensions": loaded.as_ref().dimensions(),
                    "path": plan.model_path,
                }))?;
            } else {
                println!("provider:   {}", loaded.provider.as_str());
                println!("model:      {}", loaded.as_ref().model_id());
                println!("dimensions: {}", loaded.as_ref().dimensions());
            }
            if !no_index {
                let report = if rebuild {
                    store.rebuild_index(loaded.as_ref())?
                } else {
                    store.reindex(loaded.as_ref())?
                };
                if json {
                    print_json(&report)?;
                } else {
                    println!(
                        "indexed:    {} scanned, {} FTS rows, {} embeddings",
                        report.memories_scanned, report.fts_updated, report.embeddings_updated
                    );
                }
            }
        }
        EmbeddingsCommand::Pull { model, url } => {
            use khemnora_core::embedding_model::file_name_from_url;
            let url = url
                .or_else(|| known_model(&model).and_then(|spec| spec.source.map(str::to_string)))
                .or_else(|| model.starts_with("http").then(|| model.clone()))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "no download URL known for `{model}`; pass --url or use \
                         `khem embeddings init --path <file>`"
                    )
                })?;
            let file_name = file_name_from_url(&url)
                .ok_or_else(|| anyhow::anyhow!("cannot derive a file name from `{url}`"))?;
            let destination = models_dir(config).join(file_name);
            let path = download_with_progress(&url, &destination, json)?;
            if json {
                print_json(&serde_json::json!({ "downloaded": path }))?;
            } else {
                println!("downloaded: {}", path.display());
                println!("next:       khem embeddings init --path {}", path.display());
            }
        }
        EmbeddingsCommand::Rebuild => {
            let loaded = load_embedder(config);
            if let Some(reason) = &loaded.fallback {
                bail!("no usable embedding model: {reason}");
            }
            let report = store.rebuild_index(loaded.as_ref())?;
            if json {
                print_json(&report)?;
            } else {
                println!(
                    "rebuilt:    {} scanned, {} FTS rows, {} embeddings",
                    report.memories_scanned, report.fts_updated, report.embeddings_updated
                );
            }
        }
        EmbeddingsCommand::Prune { yes } => {
            if !yes {
                bail!(
                    "pruning deletes vectors from other models (the rollback path).\n\
                     Re-run with `--yes` to confirm."
                );
            }
            let loaded = load_embedder(config);
            if loaded.fallback.is_some() || loaded.provider != EmbeddingProvider::Neural {
                bail!("the active neural model is not loaded; refusing to prune vectors");
            }
            let removed = store.prune_embeddings(loaded.as_ref().model_id())?;
            if json {
                print_json(&serde_json::json!({ "removed": removed }))?;
            } else {
                println!("pruned {removed} vector rows from inactive models");
            }
        }
    }
    Ok(())
}

fn parse_capabilities(values: &[String]) -> Result<Vec<khemnora_core::Capability>> {
    values
        .iter()
        .map(|value| khemnora_core::Capability::parse(value).map_err(Into::into))
        .collect()
}

fn run_auth(store: &mut Store, command: AuthCommand, actor: &str, json: bool) -> Result<()> {
    use khemnora_core::auth;

    match command {
        AuthCommand::Client(action) => match action {
            AuthClientCommand::Create {
                name,
                capabilities,
                expires_at,
                task_scope,
            } => {
                let issued = auth::create_client(
                    store,
                    &name,
                    parse_capabilities(&capabilities)?,
                    expires_at,
                    task_scope,
                    actor,
                )?;
                if json {
                    print_json(&serde_json::json!({
                        "client": issued.record,
                        "token": issued.token,
                    }))?;
                } else {
                    println!("client: {}", issued.record.name);
                    println!("id:     {}", issued.record.id);
                    println!("caps:   {:?}", issued.record.capabilities);
                    println!();
                    println!("TOKEN (shown once, not stored):");
                    println!("  {}", issued.token);
                    println!();
                    println!("Set it in KHEMNORA_MCP_TOKEN or a protected token file.");
                }
            }
            AuthClientCommand::List => {
                let clients = auth::list_clients(store)?;
                if json {
                    print_json(&clients)?;
                } else if clients.is_empty() {
                    println!("no MCP clients");
                } else {
                    for client in clients {
                        println!(
                            "{}  {:<20}  {:<7}  caps={:?}{}",
                            client.id,
                            client.name,
                            if client.revoked_at.is_some() {
                                "revoked"
                            } else {
                                "active"
                            },
                            client.capabilities,
                            client
                                .expires_at
                                .map(|expires| format!("  expires={expires}"))
                                .unwrap_or_default()
                        );
                    }
                }
            }
            AuthClientCommand::Rotate { client } => {
                let issued = auth::rotate_token(store, &client, actor)?;
                if json {
                    print_json(&serde_json::json!({
                        "client": issued.record,
                        "token": issued.token,
                    }))?;
                } else {
                    println!("rotated token for {}", issued.record.name);
                    println!("TOKEN (shown once):");
                    println!("  {}", issued.token);
                    println!("The previous token no longer works.");
                }
            }
            AuthClientCommand::Revoke { client, yes } => {
                if !yes {
                    bail!(
                        "revoking `{client}` immediately denies every open session.\nRe-run with `--yes` to confirm."
                    );
                }
                let record = auth::revoke_client(store, &client, actor)?;
                if json {
                    print_json(&record)?;
                } else {
                    println!("revoked: {} ({})", record.name, record.id);
                }
            }
            AuthClientCommand::Grant {
                client,
                capabilities,
            } => {
                let record = auth::set_capabilities(
                    store,
                    &client,
                    parse_capabilities(&capabilities)?,
                    actor,
                )?;
                if json {
                    print_json(&record)?;
                } else {
                    println!("{}: caps={:?}", record.name, record.capabilities);
                }
            }
        },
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

fn run_knowledge(
    store: &mut Store,
    command: KnowledgeCommand,
    actor: &str,
    json: bool,
) -> Result<()> {
    use khemnora_core::{
        KnowledgeRelationFilter, KnowledgeRelationKind, KnowledgeSubjectKind, RelationStatus,
    };

    match command {
        KnowledgeCommand::Claim(cmd) => run_knowledge_claim(store, cmd, actor, json),
        KnowledgeCommand::Entity(cmd) => run_knowledge_entity(store, cmd, actor, json),
        KnowledgeCommand::Consolidate(cmd) => run_knowledge_consolidate(store, cmd, actor, json),
        KnowledgeCommand::Proposal(cmd) => run_knowledge_proposal(store, cmd, actor, json),
        KnowledgeCommand::Job(cmd) => run_knowledge_job(store, cmd, actor, json),
        KnowledgeCommand::Scan {
            near_threshold,
            limit,
            offset,
            persist,
        } => {
            if persist {
                let report = store.persist_integrity_candidates(near_threshold, limit, offset)?;
                print_value(&report, json)?;
            } else {
                let exact = store.find_exact_duplicate_groups(limit)?;
                let normalized = store.find_normalized_duplicate_groups(limit)?;
                let near = store.find_near_duplicate_candidates(near_threshold, limit)?;
                let claims = store.analyze_claim_relations(limit)?;
                let report = serde_json::json!({
                    "exact_duplicates": exact,
                    "normalized_duplicates": normalized,
                    "near_duplicates": near,
                    "claim_relations": claims,
                });
                if json {
                    print_json(&report)?;
                } else {
                    println!("exact duplicate groups:      {}", exact.len());
                    println!("normalized duplicate groups: {}", normalized.len());
                    println!("near-duplicate candidates:   {}", near.len());
                    println!("claim relation candidates:   {}", claims.len());
                }
            }
            Ok(())
        }
        KnowledgeCommand::Relations {
            kind,
            id,
            relation,
            status,
            limit,
        } => {
            let filter = KnowledgeRelationFilter {
                subject_kind: match kind {
                    Some(raw) => Some(raw.parse::<KnowledgeSubjectKind>()?),
                    None => None,
                },
                subject_id: id,
                relation: match relation {
                    Some(raw) => Some(raw.parse::<KnowledgeRelationKind>()?),
                    None => None,
                },
                status: match status {
                    Some(raw) => Some(raw.parse::<RelationStatus>()?),
                    None => None,
                },
                limit,
            };
            let relations = store.list_knowledge_relations(&filter)?;
            if json {
                print_json(&relations)?;
            } else if relations.is_empty() {
                println!("no relations");
            } else {
                for item in &relations {
                    println!(
                        "{}  {}  {}:{} <-> {}:{}  [{}, {:.3}]",
                        item.id,
                        item.relation.as_str(),
                        item.left_kind.as_str(),
                        item.left_id,
                        item.right_kind.as_str(),
                        item.right_id,
                        item.status.as_str(),
                        item.score
                    );
                }
            }
            Ok(())
        }
        KnowledgeCommand::Review {
            id,
            confirm,
            reject,
        } => {
            let status = match (confirm, reject) {
                (true, false) => RelationStatus::Confirmed,
                (false, true) => RelationStatus::Rejected,
                _ => bail!("pass exactly one of --confirm or --reject"),
            };
            let relation = store.review_knowledge_relation(&id, status, actor)?;
            print_value(&relation, json)
        }
    }
}

fn run_knowledge_claim(
    store: &mut Store,
    command: KnowledgeClaimCommand,
    actor: &str,
    json: bool,
) -> Result<()> {
    use khemnora_core::NewClaim;

    match command {
        KnowledgeClaimCommand::Add {
            subject,
            predicate,
            object,
            memory,
            subject_entity,
            object_entity,
            number,
            unit,
            polarity,
            scope,
            valid_from,
            valid_to,
            confidence,
        } => {
            let mut draft = NewClaim::new(&subject, &predicate, &object);
            draft.memory_id = memory;
            draft.subject_entity_id = subject_entity;
            draft.object_entity_id = object_entity;
            draft.valid_from = valid_from;
            draft.valid_to = valid_to;
            draft.confidence = confidence;
            draft.polarity = polarity;
            if let Some(raw) = scope {
                let value: serde_json::Value =
                    serde_json::from_str(&raw).context("--scope must be JSON")?;
                if !value.is_object() {
                    bail!("--scope must be a JSON object");
                }
                draft.scope = value;
            }
            match (number, unit) {
                (Some(number), Some(unit)) => draft = draft.with_number(number, unit),
                (Some(_), None) => bail!("--number requires --unit"),
                (None, Some(_)) => bail!("--unit requires --number"),
                (None, None) => {}
            }
            let claim = store.add_claim(&draft, actor)?;
            print_claim(&claim, json)
        }
        KnowledgeClaimCommand::List {
            memory,
            subject,
            at,
            limit,
        } => {
            let claims = if let Some(memory) = memory {
                store.claims_for_memory(&memory)?
            } else if let Some(subject) = subject {
                match at {
                    Some(at) => store.claims_at(&at, Some(&subject), limit)?,
                    None => store.claims_for_subject(&subject, None, limit)?,
                }
            } else {
                store.list_claims(None, limit)?
            };
            if json {
                print_json(&claims)?;
            } else if claims.is_empty() {
                println!("no claims");
            } else {
                for claim in &claims {
                    println!(
                        "{}  {} {} {}  [{}]",
                        claim.id,
                        claim.subject_text,
                        claim.predicate,
                        claim.object_text,
                        claim.status
                    );
                }
            }
            Ok(())
        }
        KnowledgeClaimCommand::Show { id } => {
            let claim = store
                .get_claim(&id)?
                .ok_or_else(|| anyhow::anyhow!("claim {id} not found"))?;
            let evidence = store.claim_evidence(&id)?;
            let confidence = store.explain_claim_confidence(&id)?;
            if json {
                print_json(&serde_json::json!({
                    "claim": claim,
                    "evidence": evidence,
                    "confidence": confidence,
                }))
            } else {
                print_claim(&claim, false)?;
                println!("evidence:   {}", evidence.len());
                println!(
                    "confidence: {}",
                    confidence
                        .value
                        .map(|value| format!("{value:.3}"))
                        .unwrap_or_else(|| "unknown".to_string())
                );
                for reason in &confidence.reasons {
                    println!("  reason: {reason}");
                }
                for unknown in &confidence.unknowns {
                    println!("  unknown: {unknown}");
                }
                Ok(())
            }
        }
        KnowledgeClaimCommand::Supersede { old, new, note } => {
            let claim = store.supersede_claim(&old, &new, note.as_deref(), actor)?;
            print_claim(&claim, json)
        }
        KnowledgeClaimCommand::Retract { id, reason } => {
            let claim = store.retract_claim(&id, &reason, actor)?;
            print_claim(&claim, json)
        }
        KnowledgeClaimCommand::Evidence {
            claim,
            document,
            memory_source,
            locator,
            quote,
        } => {
            let evidence = store.add_claim_evidence(
                &claim,
                memory_source,
                document.as_deref(),
                locator.as_deref(),
                quote.as_deref(),
                actor,
            )?;
            print_value(&evidence, json)
        }
        KnowledgeClaimCommand::Reliability {
            source,
            value,
            basis,
            evidence,
        } => {
            let record = store.set_source_reliability(&source, value, &basis, evidence, actor)?;
            print_value(&record, json)
        }
    }
}

fn run_knowledge_entity(
    store: &mut Store,
    command: KnowledgeEntityCommand,
    actor: &str,
    json: bool,
) -> Result<()> {
    match command {
        KnowledgeEntityCommand::Resolve { name, entity_type } => {
            let resolution = store.resolve_entity_explained(&name, entity_type.as_deref())?;
            if json {
                print_json(&resolution)
            } else {
                match resolution {
                    khemnora_core::EntityResolution::Unique(candidate) => {
                        println!(
                            "unique: {} ({}) score {:.3}",
                            candidate.entity.name, candidate.entity.id, candidate.score
                        );
                    }
                    khemnora_core::EntityResolution::Ambiguous(candidates) => {
                        println!("ambiguous: {} candidate(s)", candidates.len());
                        for candidate in candidates {
                            println!(
                                "  {} ({}) score {:.3}: {}",
                                candidate.entity.name,
                                candidate.entity.id,
                                candidate.score,
                                candidate.reasons.join("; ")
                            );
                        }
                    }
                    khemnora_core::EntityResolution::None => println!("no match"),
                }
                Ok(())
            }
        }
        KnowledgeEntityCommand::AliasAdd {
            entity,
            alias,
            kind,
            language,
            confidence,
            memory,
        } => {
            let inserted = store.add_entity_alias(
                &entity,
                &alias,
                &kind,
                language.as_deref(),
                confidence,
                memory.as_deref(),
                actor,
            )?;
            if json {
                print_json(&serde_json::json!({ "inserted": inserted }))
            } else {
                println!(
                    "alias {alias} -> {entity}: {}",
                    if inserted { "added" } else { "updated" }
                );
                Ok(())
            }
        }
        KnowledgeEntityCommand::MergePreview { source, target } => {
            let preview = store.preview_entity_merge(&source, &target)?;
            print_value(&preview, json)
        }
        KnowledgeEntityCommand::MergePropose {
            source,
            target,
            rationale,
        } => {
            let proposal = store.propose_entity_merge(
                &source,
                &target,
                rationale.as_deref().unwrap_or(""),
                actor,
            )?;
            print_value(&proposal, json)
        }
    }
}

fn run_knowledge_consolidate(
    store: &mut Store,
    command: KnowledgeConsolidateCommand,
    actor: &str,
    json: bool,
) -> Result<()> {
    match command {
        KnowledgeConsolidateCommand::Preview { target, members } => {
            let preview = store.preview_memory_consolidation(&target, &members)?;
            print_value(&preview, json)
        }
        KnowledgeConsolidateCommand::Propose {
            target,
            members,
            rationale,
        } => {
            let proposal = store.propose_memory_consolidation(
                &target,
                &members,
                rationale.as_deref().unwrap_or(""),
                actor,
            )?;
            print_value(&proposal, json)
        }
    }
}

fn run_knowledge_proposal(
    store: &mut Store,
    command: KnowledgeProposalCommand,
    actor: &str,
    json: bool,
) -> Result<()> {
    use khemnora_core::{ConsolidationKind, ProposalStatus};

    match command {
        KnowledgeProposalCommand::Review {
            id,
            approve,
            reject,
        } => {
            let approve = match (approve, reject) {
                (true, false) => true,
                (false, true) => false,
                _ => bail!("pass exactly one of --approve or --reject"),
            };
            let proposal = store.review_consolidation_proposal(&id, approve, actor)?;
            print_value(&proposal, json)
        }
        KnowledgeProposalCommand::Apply { id } => {
            let kind = store
                .get_consolidation_proposal(&id)?
                .ok_or_else(|| anyhow::anyhow!("proposal {id} not found"))?
                .kind;
            match kind {
                ConsolidationKind::MemoryMerge => {
                    let outcome = store.apply_consolidation(&id, actor)?;
                    print_value(&outcome, json)
                }
                ConsolidationKind::EntityMerge => {
                    let outcome = store.apply_entity_merge(&id, actor)?;
                    print_value(&outcome, json)
                }
                ConsolidationKind::ClaimSupersede => {
                    bail!("claim supersession is applied with `khem knowledge claim supersede`")
                }
            }
        }
        KnowledgeProposalCommand::Revert { id } => {
            let kind = store
                .get_consolidation_proposal(&id)?
                .ok_or_else(|| anyhow::anyhow!("proposal {id} not found"))?
                .kind;
            match kind {
                ConsolidationKind::MemoryMerge => {
                    let outcome = store.revert_consolidation(&id, actor)?;
                    print_value(&outcome, json)
                }
                ConsolidationKind::EntityMerge => {
                    let outcome = store.revert_entity_merge(&id, actor)?;
                    print_value(&outcome, json)
                }
                ConsolidationKind::ClaimSupersede => {
                    bail!("claim supersession has no consolidation reversal")
                }
            }
        }
        KnowledgeProposalCommand::History { id } => {
            let history = store.consolidation_history(&id)?;
            print_value(&history, json)
        }
        KnowledgeProposalCommand::List { status, limit } => {
            let status = match status {
                Some(raw) => Some(raw.parse::<ProposalStatus>()?),
                None => None,
            };
            let proposals = store.list_consolidation_proposals(status, limit)?;
            print_value(&proposals, json)
        }
    }
}

fn run_knowledge_job(
    store: &mut Store,
    command: KnowledgeJobCommand,
    actor: &str,
    json: bool,
) -> Result<()> {
    use khemnora_core::{KnowledgeJobKind, KnowledgeJobStatus};

    match command {
        KnowledgeJobCommand::Create {
            kind,
            batch_size,
            max_batches,
        } => {
            let kind = kind.parse::<KnowledgeJobKind>()?;
            let job = store.create_knowledge_job(kind, batch_size, max_batches, actor)?;
            print_value(&job, json)
        }
        KnowledgeJobCommand::Run { id, max_batches } => {
            let job = store.run_knowledge_job(&id, max_batches, actor)?;
            print_value(&job, json)
        }
        KnowledgeJobCommand::Cancel { id } => {
            let job = store.cancel_knowledge_job(&id, actor)?;
            print_value(&job, json)
        }
        KnowledgeJobCommand::List { status, limit } => {
            let status = match status {
                Some(raw) => Some(raw.parse::<KnowledgeJobStatus>()?),
                None => None,
            };
            let jobs = store.list_knowledge_jobs(status, limit)?;
            print_value(&jobs, json)
        }
    }
}

fn print_claim(claim: &khemnora_core::Claim, json: bool) -> Result<()> {
    if json {
        return print_json(claim);
    }
    println!("id:        {}", claim.id);
    println!("subject:   {}", claim.subject_text);
    println!("predicate: {}", claim.predicate);
    println!(
        "object:    {}{}",
        claim.object_text,
        match &claim.object_unit {
            Some(unit) => format!(" {unit}"),
            None => String::new(),
        }
    );
    println!("polarity:  {}", claim.polarity);
    println!("scope:     {}", claim.scope);
    println!(
        "valid:     {} .. {}",
        claim.valid.from.as_deref().unwrap_or("unknown"),
        claim.valid.to.as_deref().unwrap_or("unknown")
    );
    println!(
        "tx:        {} .. {}",
        claim.tx_from,
        claim.tx_to.as_deref().unwrap_or("open")
    );
    println!("status:    {}", claim.status);
    println!(
        "confidence: {}",
        claim
            .confidence
            .map(|value| format!("{value:.3}"))
            .unwrap_or_else(|| "unknown".to_string())
    );
    if let Some(superseded_by) = &claim.superseded_by {
        println!("superseded by: {superseded_by}");
    }
    Ok(())
}

fn print_value<T: serde::Serialize>(value: &T, json: bool) -> Result<()> {
    if json {
        print_json(value)
    } else {
        println!("{}", serde_json::to_string_pretty(value)?);
        Ok(())
    }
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

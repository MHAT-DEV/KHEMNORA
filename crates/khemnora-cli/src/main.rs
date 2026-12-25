use std::fs;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

mod knowledge_engine_cli;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use khemnora_core::model_hub::ModelDownloadNotice;
use khemnora_core::{
    analyze_contradictions, consolidate_memories, enrich_memory, extract_memories,
    extract_structured_knowledge, hf_connect_user, hf_disconnect_user, hf_identity_status,
    persist_extraction, provider_for_vault, related_memories, suggest_relationships,
    summarize_memories, summarize_memory, Config, ContextProfile, ContextRequest, EmbeddingPlan,
    EmbeddingProvider, Entity, EvaluationCase, HandoffRequest, HeuristicTokenizer, HfClient,
    ImportOptions, LoadedEmbedder, Memory, MemoryExport, MemoryFilter, MemoryKind, MemoryPatch,
    ModelFeature, NewDocument, NewEntity, NewMemory, NewNotification, NewRelationship,
    Notification, NotificationCategory, NotificationFilter, NotificationSeverity, RetrievalQuery,
    SearchMode, Store, SummaryOptions, VerificationStatus,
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
    /// Runtime component inventory and cached readiness checks
    #[command(subcommand)]
    Components(ComponentsCommand),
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
    /// Export memories with supported provenance as a JSON document
    Export {
        /// Destination file; must not already exist
        #[arg(long)]
        to: PathBuf,
        /// Include archived memories
        #[arg(long)]
        include_archived: bool,
    },
    /// Import a memory export (additive; never overwrites)
    Import {
        /// Source export file
        #[arg(long)]
        from: PathBuf,
        /// Keep valid records when some records are invalid
        #[arg(long)]
        skip_invalid: bool,
        /// Validate and report without writing
        #[arg(long)]
        dry_run: bool,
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
        /// Print why each hit was returned (measured signals only)
        #[arg(long)]
        explain: bool,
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
    /// Measure Thai/English retrieval quality on a local corpus
    Benchmark {
        /// Benchmark JSON; the built-in corpus is used when omitted
        #[arg(long)]
        dataset: Option<PathBuf>,
        /// Built-in corpus when --dataset is omitted: v1 (default), paraphrase or maintenance
        #[arg(long, default_value = "v1")]
        corpus: String,
        /// Relevance channels: hybrid, lexical or semantic
        #[arg(long, default_value = "hybrid")]
        mode: String,
        /// Remove repeated content from the result page
        #[arg(long)]
        deduplicate: bool,
        /// Apply maximal marginal relevance to the result page
        #[arg(long)]
        diversify: bool,
        /// Previously saved JSON report; exit non-zero on any per-group regression
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Repeat the run to show variance (1-10); neural scores are not bit-reproducible
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        /// Print each query that did not retrieve all of its relevant memories
        #[arg(long)]
        show_misses: bool,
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
    /// Local GGUF text generation runtime (llama.cpp)
    #[command(subcommand)]
    Generation(GenerationCommand),
    /// Knowledge intelligence: claims, integrity, provenance and consolidation
    #[command(subcommand)]
    Knowledge(KnowledgeCommand),
    /// Multi-layered cognitive and agentic memory
    #[command(subcommand)]
    Cognitive(CognitiveCommand),
    /// Durable notifications for the desktop Notifications Hub
    #[command(subcommand)]
    Notif(NotifCommand),
    /// Read-only knowledge engine: Git sources, packs, search and AI Brain retrieval
    #[command(subcommand)]
    Brain(knowledge_engine_cli::BrainCommand),
}

#[derive(Subcommand)]
enum NotifCommand {
    /// List notifications, newest first
    List {
        /// Only unread entries
        #[arg(long)]
        unread: bool,
        /// Only warnings, errors and critical entries
        #[arg(long)]
        important: bool,
        /// update, model, task, agent, vault, system or security
        #[arg(long)]
        category: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Unread and important counts
    Summary,
    /// Mark one notification read, or unread with --unread
    Read {
        id: String,
        #[arg(long)]
        unread: bool,
    },
    /// Mark every active notification read
    ReadAll,
    /// Dismiss one notification
    Dismiss { id: String },
    /// Restore a dismissed notification
    Restore { id: String },
    /// Resolve one notification, or reopen it with --reopen
    Resolve {
        id: String,
        #[arg(long)]
        reopen: bool,
    },
    /// Delete dismissed or resolved entries older than N days
    Clear {
        #[arg(long, default_value_t = 30)]
        older_than_days: u32,
    },
    /// Dismiss expired notifications
    Expire,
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
    /// Review duplicate, conflict, outdated and provenance issues
    #[command(subcommand)]
    Quality(KnowledgeQualityCommand),
    /// Classify memories related to one record (read-only, no model)
    Related {
        id: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Explain a bounded path between two memories (read-only)
    Connection {
        from: String,
        to: String,
        #[arg(long)]
        depth: Option<usize>,
        #[arg(long)]
        nodes: Option<usize>,
    },
}

#[derive(Subcommand)]
enum KnowledgeQualityCommand {
    /// Detect quality issues (read-only)
    Scan {
        #[arg(long, default_value_t = 0.6)]
        near_threshold: f64,
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Also show issues that were dismissed or resolved
        #[arg(long)]
        include_decided: bool,
    },
    /// List stored review decisions
    Decisions,
    /// Dismiss one issue as a false positive
    Dismiss {
        issue: String,
        #[arg(long)]
        note: Option<String>,
        /// Near-duplicate threshold used when the issue was detected
        #[arg(long, default_value_t = 0.6)]
        near_threshold: f64,
    },
    /// Mark one issue resolved after handling it
    Resolve {
        issue: String,
        #[arg(long)]
        note: Option<String>,
        /// Near-duplicate threshold used when the issue was detected
        #[arg(long, default_value_t = 0.6)]
        near_threshold: f64,
    },
    /// Remove a decision and reopen the issue
    Reopen { issue: String },
    /// Explicitly compare one issue's memories with the local model (advisory)
    Compare {
        issue: String,
        /// Near-duplicate threshold used when the issue was detected
        #[arg(long, default_value_t = 0.6)]
        near_threshold: f64,
    },
    /// Mark one memory of an issue as superseded by a newer one
    ///
    /// Stores a `supersedes` link and resolves the issue with a note. Neither
    /// memory is edited, archived or deleted.
    Supersede {
        issue: String,
        /// The newer memory that supersedes the old one
        #[arg(long)]
        by: String,
        /// The old memory; optional when the issue references exactly two
        #[arg(long)]
        superseded: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// Near-duplicate threshold used when the issue was detected
        #[arg(long, default_value_t = 0.6)]
        near_threshold: f64,
    },
    /// Remove a recorded supersession link and reopen the issue
    ///
    /// Memories are kept. Only the link and the review decision are removed.
    Unsupersede {
        issue: String,
        /// Near-duplicate threshold used when the issue was detected
        #[arg(long, default_value_t = 0.6)]
        near_threshold: f64,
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
    /// Undo a supersession and make the earlier claim current again
    UndoSupersede {
        id: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Show the supersession chain for a claim, oldest first
    History { id: String },
    /// Explain how two claims relate: contradiction, temporal, duplicate
    Explain { left: String, right: String },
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
    /// List an entity's aliases with their review metadata
    AliasList { entity: String },
    /// Remove one alias by name
    AliasRemove { entity: String, alias: String },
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
enum CognitiveCommand {
    /// Show cognitive state: layers, working memory, proposals, events and policy
    Status,
    /// Working-memory sessions and their items
    #[command(subcommand)]
    Working(CognitiveWorkingCommand),
    /// Observe content and run the cognitive encode pipeline
    Observe {
        /// Content to observe
        content: String,
        /// Agent id performing the observation
        #[arg(long, default_value = "cli")]
        agent: String,
        /// Project id this observation belongs to
        #[arg(long)]
        project: Option<String>,
        /// Working session to update with the outcome
        #[arg(long)]
        session: Option<String>,
        /// user_assertion, agent_observation, tool_result, retrieved_document or inference
        #[arg(long, default_value = "agent_observation")]
        source: String,
        /// Force a memory layer: working, episodic, semantic or procedural
        #[arg(long)]
        layer: Option<String>,
        /// Tag to attach (repeatable)
        #[arg(long = "tag")]
        tag: Vec<String>,
        /// Entity name to resolve and link (repeatable)
        #[arg(long = "entity")]
        entity: Vec<String>,
        /// RFC 3339 start of validity
        #[arg(long)]
        valid_from: Option<String>,
        /// RFC 3339 end of validity
        #[arg(long)]
        valid_to: Option<String>,
        /// Persist a source document first (requires --document-content)
        #[arg(long)]
        document_title: Option<String>,
        /// Content of the source document persisted before observing
        #[arg(long)]
        document_content: Option<String>,
    },
    /// Retrieve with contextual re-ranking and per-hit explanations
    Search {
        /// Retrieval text
        query: String,
        /// Working session whose active context re-ranks hits
        #[arg(long)]
        session: Option<String>,
        /// Project context used for per-project retrieval learning
        #[arg(long)]
        project: Option<String>,
        /// Current task or goal used by the goal signal
        #[arg(long)]
        goal: Option<String>,
        /// RFC 3339 instant used for temporal validity
        #[arg(long)]
        as_of: Option<String>,
        /// Relevance channels: hybrid, lexical or semantic
        #[arg(long, default_value = "hybrid")]
        mode: String,
        /// Maximum number of hits
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Do not record retrieval usage counters
        #[arg(long)]
        no_usage: bool,
        /// Copy hits into the working session as retrieved items
        #[arg(long)]
        remember_in_working: bool,
    },
    /// Find or propose episodic consolidation
    Consolidate {
        /// Maximum candidates or proposals
        #[arg(long, default_value_t = 5)]
        limit: usize,
        /// Prepare reviewable synthesis proposals instead of listing candidates
        #[arg(long)]
        propose: bool,
        /// Actor recorded on proposals
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Run one bounded reflection pass
    Reflect {
        /// Scope label recorded with the run
        #[arg(long, default_value = "recent")]
        scope: String,
        /// Prepare reviewable proposals for the findings
        #[arg(long)]
        propose: bool,
        /// Actor recorded on the run and its proposals
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Reviewable cognitive proposals
    #[command(subcommand)]
    Proposal(CognitiveProposalCommand),
    /// Autonomy policies
    #[command(subcommand)]
    Policy(CognitivePolicyCommand),
    /// Durable cognitive event outbox
    #[command(subcommand)]
    Event(CognitiveEventCommand),
    /// Configurable, explainable memory score weights
    #[command(subcommand)]
    Score(CognitiveScoreCommand),
    /// Protection limits per agent, project or global scope
    #[command(subcommand)]
    Limits(CognitiveLimitsCommand),
    /// Recent operational memory decisions
    #[command(subcommand)]
    Decision(CognitiveDecisionCommand),
    /// Assemble an adaptive, budgeted context package for a task
    Context {
        /// Task the package is assembled for
        task: String,
        /// Working session whose active context participates
        #[arg(long)]
        session: Option<String>,
        /// Current goal or task text used by the goal signal
        #[arg(long)]
        goal: Option<String>,
        /// RFC 3339 instant used for temporal validity
        #[arg(long)]
        as_of: Option<String>,
        /// Token budget
        #[arg(long, default_value_t = 2000)]
        budget: usize,
        /// Maximum included memories
        #[arg(long, default_value_t = 12)]
        max_items: usize,
        /// Restrict to a layer: working, episodic, semantic or procedural (repeatable)
        #[arg(long = "layer")]
        layer: Vec<String>,
        /// Exclude episodic memories
        #[arg(long)]
        no_episodes: bool,
        /// Exclude procedural memories
        #[arg(long)]
        no_procedures: bool,
        /// Print the deterministic Markdown rendering instead of JSON
        #[arg(long)]
        render: bool,
    },
    /// Inspect one memory across cognitive layers and provenance
    Inspect {
        /// Memory id
        memory_id: String,
    },
    /// Task feedback and reversible relevance learning
    #[command(subcommand)]
    Feedback(CognitiveFeedbackCommand),
    /// Durable, bounded memory maintenance tasks
    #[command(subcommand)]
    Maintenance(CognitiveMaintenanceCommand),
    /// Learned retrieval signals, bounded online learning and evaluation
    #[command(subcommand)]
    Learning(CognitiveLearningCommand),
    /// Memory utility estimates and their reversible history
    #[command(subcommand)]
    Utility(CognitiveUtilityCommand),
    /// Memory evolution runs and findings
    #[command(subcommand)]
    Evolution(CognitiveEvolutionCommand),
    /// Memory Intelligence: useful, underused, gaps, proposals and progress
    Insights {
        /// Maximum entries per section
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum CognitiveWorkingCommand {
    /// Open a working session
    Create {
        /// Goal of the session
        #[arg(long)]
        goal: Option<String>,
        /// Project this session belongs to
        #[arg(long)]
        project: Option<String>,
        /// Agent id owning the session
        #[arg(long, default_value = "cli")]
        agent: String,
        /// Lifetime in minutes (default: the core default)
        #[arg(long)]
        ttl_minutes: Option<i64>,
    },
    /// List working sessions
    List {
        /// Filter by status: active, closed or expired
        #[arg(long)]
        status: Option<String>,
        /// Maximum sessions
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show one session together with its items
    Show {
        /// Session id
        id: String,
    },
    /// Close a session (items stay for inspection)
    Close {
        /// Session id
        id: String,
    },
    /// Add or refresh one working item
    Add {
        /// Session id
        session: String,
        /// goal, task, observation, hypothesis, retrieved, decision, question or note
        #[arg(long, default_value = "note")]
        role: String,
        /// Item text
        #[arg(long)]
        content: String,
        /// Importance in 0.0..=1.0
        #[arg(long, default_value_t = 0.5)]
        importance: f64,
        /// Pin the item so it ranks first
        #[arg(long)]
        pinned: bool,
        /// Link the item to an existing memory
        #[arg(long)]
        memory: Option<String>,
    },
    /// List items of a session
    Items {
        /// Session id
        session: String,
        /// Include items past their expiry
        #[arg(long)]
        include_expired: bool,
        /// Maximum items
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Assemble the budgeted context of a session
    Context {
        /// Session id
        session: String,
        /// Token budget
        #[arg(long, default_value_t = 800)]
        budget: usize,
    },
    /// Delete expired items, optionally scoped to one session
    Prune {
        /// Restrict to one session
        #[arg(long)]
        session: Option<String>,
        /// RFC 3339 instant (default: now)
        #[arg(long)]
        at: Option<String>,
    },
}

#[derive(Subcommand)]
enum CognitiveProposalCommand {
    /// List proposals
    List {
        /// proposed, approved, rejected, applied, reverted or failed
        #[arg(long)]
        status: Option<String>,
        /// encode, update, archive, link, consolidate or supersede
        #[arg(long)]
        kind: Option<String>,
        /// Maximum proposals
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show one proposal
    Show {
        /// Proposal id
        id: String,
    },
    /// Approve or reject a proposal
    Review {
        /// Proposal id
        id: String,
        /// Approve the proposal
        #[arg(long, conflicts_with = "reject")]
        approve: bool,
        /// Reject the proposal
        #[arg(long)]
        reject: bool,
        /// Who reviewed it
        #[arg(long, default_value = "cli")]
        reviewer: String,
    },
    /// Apply an approved proposal
    Apply {
        /// Proposal id
        id: String,
    },
    /// Revert an applied proposal
    Revert {
        /// Proposal id
        id: String,
    },
    /// Show recorded apply/revert steps
    History {
        /// Proposal id
        id: String,
    },
}

#[derive(Subcommand)]
enum CognitivePolicyCommand {
    /// List stored policies
    List {
        /// Maximum policies
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show the policy stored for one scope
    Get {
        /// global, agent, project or memory
        #[arg(long, default_value = "global")]
        scope_kind: String,
        /// Scope id (empty for global)
        #[arg(long, default_value = "")]
        scope_id: String,
    },
    /// Create or replace the policy for one scope
    Set {
        /// global, agent, project or memory
        #[arg(long, default_value = "global")]
        scope_kind: String,
        /// Scope id (empty for global)
        #[arg(long, default_value = "")]
        scope_id: String,
        /// observe, assisted, autonomous or restricted
        #[arg(long, default_value = "assisted")]
        autonomy: String,
        /// Operation the policy allows (repeatable)
        #[arg(long = "allow-operation")]
        allow_operation: Vec<String>,
        /// Memory layer the policy allows (repeatable)
        #[arg(long = "allow-kind")]
        allow_kind: Vec<String>,
        /// Operation that always needs approval (repeatable)
        #[arg(long = "require-approval")]
        require_approval: Vec<String>,
        /// Escalate autonomous changes above this importance
        #[arg(long)]
        max_importance: Option<f64>,
        /// Allow autonomous changes to sensitive content
        #[arg(long)]
        allow_sensitive: bool,
    },
    /// Delete the policy of one scope
    Delete {
        /// global, agent, project or memory
        #[arg(long, default_value = "global")]
        scope_kind: String,
        /// Scope id (empty for global)
        #[arg(long, default_value = "")]
        scope_id: String,
    },
}

#[derive(Subcommand)]
enum CognitiveEventCommand {
    /// List outbox events
    List {
        /// pending, processing, done, failed or dead
        #[arg(long)]
        status: Option<String>,
        /// Maximum events
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Run one bounded worker pass
    Process {
        /// Worker name recorded on claimed events
        #[arg(long, default_value = "cli")]
        worker: String,
        /// Maximum events to process
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum CognitiveScoreCommand {
    /// Show the persisted score weights
    Get,
    /// Update score weights (absent flags keep the stored values)
    Set {
        #[arg(long)]
        novelty: Option<f64>,
        /// Weight of goal relevance
        #[arg(long)]
        goal: Option<f64>,
        /// Weight of long-term usefulness
        #[arg(long)]
        usefulness: Option<f64>,
        #[arg(long)]
        recurrence: Option<f64>,
        #[arg(long)]
        user_importance: Option<f64>,
        /// Weight of source reliability
        #[arg(long)]
        source: Option<f64>,
        #[arg(long)]
        confidence: Option<f64>,
        /// Weight of temporal freshness
        #[arg(long)]
        freshness: Option<f64>,
        /// Weight of retrieval frequency
        #[arg(long)]
        retrieval: Option<f64>,
        /// Weight of relationship density
        #[arg(long)]
        relationship: Option<f64>,
        /// Weight subtracted for contradiction risk
        #[arg(long)]
        contradiction: Option<f64>,
        /// Partial JSON object of weights, for example '{"goal_relevance":0.2}'
        #[arg(long = "json-weights")]
        json_weights: Option<String>,
    },
}

#[derive(Subcommand)]
enum CognitiveLimitsCommand {
    /// List stored limit rows
    List {
        /// Maximum rows
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show limits stored for one scope
    Get {
        /// global, agent or project
        #[arg(long, default_value = "global")]
        scope_kind: String,
        /// Scope id (empty for global)
        #[arg(long, default_value = "")]
        scope_id: String,
    },
    /// Create or replace limits for one scope
    Set {
        /// global, agent or project
        #[arg(long, default_value = "global")]
        scope_kind: String,
        /// Scope id (empty for global)
        #[arg(long, default_value = "")]
        scope_id: String,
        #[arg(long)]
        creations_per_hour: Option<i64>,
        #[arg(long)]
        proposals_per_hour: Option<i64>,
        #[arg(long)]
        working_sessions: Option<i64>,
        #[arg(long)]
        reflection_proposals: Option<i64>,
        #[arg(long)]
        events_per_run: Option<i64>,
        #[arg(long)]
        max_auto_importance: Option<f64>,
        /// Layer whose existing memories need review (repeatable)
        #[arg(long = "protect-layer")]
        protect_layer: Vec<String>,
    },
    /// Delete limits stored for one scope
    Delete {
        /// global, agent or project
        #[arg(long, default_value = "global")]
        scope_kind: String,
        /// Scope id (empty for global)
        #[arg(long, default_value = "")]
        scope_id: String,
    },
}

#[derive(Subcommand)]
enum CognitiveDecisionCommand {
    /// List recent decisions, newest first
    List {
        /// Restrict to one agent
        #[arg(long)]
        agent: Option<String>,
        /// Maximum decisions
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Subcommand)]
// Clap builds this command tree once; boxing a variant only complicates it.
#[allow(clippy::large_enum_variant)]
enum CognitiveFeedbackCommand {
    /// Record task feedback and optionally apply utility adjustments
    Record {
        /// Task the feedback is about
        #[arg(long)]
        task: String,
        /// Working session the task used (credits its retrieved memories)
        #[arg(long)]
        session: Option<String>,
        /// Task outcome: success, partial or failure
        #[arg(long)]
        outcome: Option<String>,
        /// Memory that helped (repeatable)
        #[arg(long = "useful")]
        useful: Vec<String>,
        /// Memory that was irrelevant (repeatable)
        #[arg(long = "irrelevant")]
        irrelevant: Vec<String>,
        /// Information that was missing (repeatable)
        #[arg(long = "missing")]
        missing: Vec<String>,
        /// Memory that was outdated (repeatable)
        #[arg(long = "outdated")]
        outdated: Vec<String>,
        /// Memory the user corrected (repeatable)
        #[arg(long = "corrected")]
        corrected: Vec<String>,
        /// Memory whose context was expanded (repeatable)
        #[arg(long = "expanded")]
        expanded: Vec<String>,
        /// Procedure that worked (repeatable)
        #[arg(long = "procedure-ok")]
        procedure_ok: Vec<String>,
        /// Procedure that failed (repeatable)
        #[arg(long = "procedure-failed")]
        procedure_failed: Vec<String>,
        /// Knowledge worth retaining (repeatable)
        #[arg(long = "new-knowledge")]
        new_knowledge: Vec<String>,
        /// Agent's own assessment, kept as an opinion
        #[arg(long = "self-evaluation")]
        self_evaluation: Option<String>,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        project: Option<String>,
        /// Store the feedback without applying utility adjustments
        #[arg(long = "no-apply")]
        no_apply: bool,
    },
    /// List stored task feedback
    List {
        /// Restrict to one agent
        #[arg(long)]
        agent: Option<String>,
        /// Maximum entries
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show one feedback entry with its adjustments
    Show {
        /// Feedback id
        id: String,
    },
    /// Revert one feedback entry's applied adjustments
    Revert {
        /// Feedback id
        id: String,
    },
    /// Record explicit positive or negative feedback for a memory
    Memory {
        /// Memory id
        memory_id: String,
        /// Mark the memory as useful
        #[arg(long, conflicts_with = "negative")]
        positive: bool,
        /// Mark the memory as not useful
        #[arg(long)]
        negative: bool,
    },
}

#[derive(Subcommand)]
enum CognitiveMaintenanceCommand {
    /// Create a durable maintenance task
    Create {
        /// embedding, graph_associations, duplicate_scan, episode_consolidation,
        /// stale_knowledge, contradiction_scan, importance_recalculation,
        /// archive_recommendations, retrieval_learning, utility_recalculation,
        /// memory_evolution or working_memory_prune
        #[arg(long)]
        kind: String,
        #[arg(long, default_value_t = 50)]
        batch_size: usize,
        #[arg(long, default_value_t = 10)]
        max_batches: usize,
        /// JSON object with handler options
        #[arg(long)]
        payload: Option<String>,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Run up to max_batches of a task
    Run {
        /// Maintenance task id
        id: String,
        /// Worker name recorded on the run
        #[arg(long, default_value = "cli")]
        worker: String,
    },
    /// List maintenance tasks
    List {
        /// pending, running, completed, failed or cancelled
        #[arg(long)]
        status: Option<String>,
        /// Maximum tasks
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show one maintenance task
    Show {
        /// Maintenance task id
        id: String,
    },
    /// Request cancellation of a task
    Cancel {
        /// Maintenance task id
        id: String,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
}

#[derive(Subcommand)]
enum CognitiveLearningCommand {
    /// Show adaptive settings and learned contexts
    Status {
        /// Restrict weights to one context key
        #[arg(long)]
        context: Option<String>,
    },
    /// Inspect learned signal multipliers
    Weights {
        /// One context key; omit to list bounded contexts
        #[arg(long)]
        context: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Inspect reversible learning history
    History {
        #[arg(long)]
        context: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Restore the snapshot before one history entry
    Revert {
        history_id: i64,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Reset one context or every learned context to neutral
    Reset {
        #[arg(long)]
        context: Option<String>,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Apply learned multipliers again
    Enable {
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Stop applying and updating learned multipliers
    Disable {
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Record an explicit label for one memory
    Label {
        memory_id: String,
        /// useful, irrelevant, outdated, procedure_success, procedure_failure,
        /// corrected, expanded, task_success, task_failure or caution
        #[arg(long)]
        signal: String,
        /// Explicit context key; otherwise derived from --project/--task
        #[arg(long)]
        context: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Pull multipliers toward neutral with the configured daily decay
    Decay {
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Detect ranking collapse or one-sided evidence per context
    Health {
        /// One context key; omit to inspect every learned context
        #[arg(long)]
        context: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Re-run the representative evaluation and fall back on regression
    Guard {
        /// Minimum acceptable Recall@10 delta versus baseline
        #[arg(long)]
        min_recall_delta: Option<f64>,
        /// Minimum acceptable MRR delta versus baseline
        #[arg(long)]
        min_mrr_delta: Option<f64>,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Measure baseline versus adaptive retrieval on a dataset
    Evaluate {
        /// Dataset JSON; the built-in Thai/English corpus is used when omitted
        #[arg(long)]
        dataset: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum CognitiveUtilityCommand {
    /// Show the current estimate for one memory
    Show { memory_id: String },
    /// List stored estimates, strongest first
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Inspect reversible utility history
    History {
        #[arg(long)]
        memory: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Restore one utility history entry when nothing newer changed it
    Revert {
        history_id: i64,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// Recompute and persist one estimate
    Refresh {
        memory_id: String,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
}

#[derive(Subcommand)]
enum CognitiveEvolutionCommand {
    /// Inspect a bounded page and prepare reviewable proposals
    Run {
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Record findings without preparing proposals
        #[arg(long)]
        no_proposals: bool,
        #[arg(long, default_value = "cli")]
        agent: String,
    },
    /// List stored evolution runs
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show one evolution run with every finding
    Show { run_id: String },
    /// Recent findings across stored runs
    Findings {
        #[arg(long, default_value_t = 50)]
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
    /// Inspect the configured model's architecture, prefixes and multilingual suitability
    Capability,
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
    /// Find Hugging Face models for a feature (nothing is downloaded)
    Recommend {
        /// embedding, text_generation or reranking
        #[arg(long, default_value = "embedding")]
        feature: String,
        #[arg(long, default_value_t = 5)]
        limit: usize,
    },
    /// Search Hugging Face model repositories (anonymous unless connected)
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Show one Hugging Face model repository and its files
    Show { repo: String },
    /// Inspect, connect or disconnect your own Hugging Face identity
    Auth {
        #[command(subcommand)]
        action: HfAuthCommand,
    },
    /// Show detected CPU, memory, GPU and backend acceleration
    Hardware,
    /// Load a model and verify real embedding inference, storing the evidence
    Verify {
        /// Model file; defaults to the active or first installed model
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Download one GGUF file from Hugging Face after explicit confirmation
    Download {
        /// Repository id, for example owner/model
        repo: String,
        /// File inside the repository; defaults to its smallest GGUF
        #[arg(long)]
        file: Option<String>,
        /// Confirm the download
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum GenerationCommand {
    /// Show the generation model, backend, hardware and stored runtime evidence
    Status {
        /// Model file; defaults to the configured generation model
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Generate text locally, streaming to stdout unless --json/--no-stream
    Run {
        /// Prompt text (stdin is read when omitted and not a terminal)
        prompt: Option<String>,
        /// Read the prompt from a UTF-8 file
        #[arg(long, conflicts_with = "prompt")]
        prompt_file: Option<PathBuf>,
        /// Generation model file; overrides the configured model
        #[arg(long)]
        path: Option<PathBuf>,
        /// Maximum generated tokens
        #[arg(long)]
        max_tokens: Option<u32>,
        /// Context window in tokens (0 = automatic)
        #[arg(long)]
        context: Option<u32>,
        #[arg(long)]
        temperature: Option<f32>,
        #[arg(long)]
        top_k: Option<i32>,
        #[arg(long)]
        top_p: Option<f32>,
        #[arg(long)]
        repeat_penalty: Option<f32>,
        #[arg(long)]
        seed: Option<u32>,
        /// Stop sequence (repeatable); it is not included in the output
        #[arg(long = "stop")]
        stop: Vec<String>,
        /// Do not wrap the prompt in the model chat template
        #[arg(long)]
        no_chat_template: bool,
        /// Collect the result and print it once instead of streaming
        #[arg(long)]
        no_stream: bool,
        /// Cancel cooperatively after this many milliseconds
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    /// Prove real generation inference by loading a model, storing the evidence
    Verify {
        /// Model file; defaults to the configured generation model
        #[arg(long)]
        path: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum HfAuthCommand {
    /// Show whether your own Hugging Face identity is connected
    Status,
    /// Store your own token in the OS credential store
    Connect {
        /// File containing the token (never pass it on the command line)
        #[arg(long)]
        token_file: Option<PathBuf>,
    },
    /// Remove your stored Hugging Face identity
    Disconnect,
}

#[derive(Subcommand)]
enum ComponentsCommand {
    /// Show readiness, versions, missing parts and cached status
    Status {
        /// Bypass the validated cache and re-check every component
        #[arg(long)]
        refresh: bool,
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
        /// Refuse the update unless the stored revision still matches
        #[arg(long)]
        expected_revision: Option<i64>,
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
    /// Improve, tag and cross-check one memory (review before applying)
    Enrich {
        id: String,
        /// Apply the proposed content, summary and tags as a new revision
        #[arg(long)]
        apply: bool,
    },
    /// Extract summary, facts, entities, concepts and suggested memories
    ExtractKnowledge {
        /// Inline text
        content: Option<String>,
        /// Read text from a UTF-8 file
        #[arg(long, value_name = "PATH", conflicts_with = "content")]
        content_file: Option<PathBuf>,
        /// Store the suggested memories after the extraction is shown
        #[arg(long)]
        save: bool,
    },
    /// Summarize several memories with bounded batching
    SummarizeCollection {
        /// Memory ids; when empty, memories are selected by tag or recency
        #[arg(long = "id")]
        ids: Vec<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Approximate character budget for one model batch
        #[arg(long, default_value_t = 6000)]
        batch_chars: usize,
        /// Store the summary as a new memory with its source ids
        #[arg(long)]
        save: bool,
    },
    /// Summarize user-provided text
    SummarizeText {
        /// Inline text
        content: Option<String>,
        /// Read text from a UTF-8 file
        #[arg(long, value_name = "PATH", conflicts_with = "content")]
        content_file: Option<PathBuf>,
        /// Maximum characters sent to the model
        #[arg(long, default_value_t = 12000)]
        max_chars: usize,
    },
    /// Show which language provider and model the vault resolves to
    Provider,
    /// Evaluate the configured model on fixed quality probes
    Capability {
        /// Only show one task (for example summarization or structured_extraction)
        #[arg(long)]
        task: Option<String>,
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
    /// Create a relationship: `rel add <from-entity> <relation> <to-entity>`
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
            let preserved = preserved_vaults(&database);
            let supported_schema = khemnora_core::migrations::latest_version();
            let database_is_newer = info
                .as_ref()
                .is_some_and(|item| item.schema_version > supported_schema);
            let restore = khemnora_core::backup::restore_state(&database);
            let pre_migration = pre_migration_backups(&database, key.as_deref());
            let status = serde_json::json!({
                "vault": vault_dir,
                "database": database,
                "app_version": env!("CARGO_PKG_VERSION"),
                "supported_schema_version": supported_schema,
                "initialized": database.exists(),
                "database_size": info.as_ref().map(|item| item.size_bytes),
                "schema_version": info.as_ref().map(|item| item.schema_version),
                "database_is_newer": database_is_newer,
                "integrity_ok": database_error.is_none(),
                "integrity_error": database_error,
                "rollback": {
                    "automatic": false,
                    "policy": "manual-verified-restore",
                    "reason": if database_is_newer {
                        "this build cannot open the vault schema"
                    } else {
                        "a binary rollback alone does not choose a database state"
                    },
                },
                "restore": {
                    "interrupted": restore.interrupted(),
                    "database_exists": restore.database_exists,
                    "journal_present": restore.journal_present,
                    "journal": restore.journal.as_ref().map(|journal| serde_json::json!({
                        "source": journal.source,
                        "preserved": journal.preserved,
                        "started_at": journal.started_at,
                    })),
                    "preserved": restore.preserved
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>(),
                },
                "pre_migration_backups": pre_migration,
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
                println!(
                    "build:     v{} supports schema up to v{}",
                    env!("CARGO_PKG_VERSION"),
                    supported_schema
                );
                if database_is_newer {
                    println!(
                        "action:    this build is older than the vault; install the newer build \
                         again, or restore a pre-migration backup with a matching build"
                    );
                }
                if restore.interrupted() {
                    println!(
                        "restore:   interrupted (database {}, journal {})",
                        if restore.database_exists {
                            "present"
                        } else {
                            "missing"
                        },
                        if restore.journal_present {
                            "present"
                        } else {
                            "absent"
                        }
                    );
                }
                if pre_migration.is_empty() {
                    println!("snapshots: none");
                } else {
                    for snapshot in &pre_migration {
                        println!(
                            "snapshot:  {} (schema {}, {})",
                            snapshot["name"].as_str().unwrap_or("?"),
                            snapshot["schema_version"]
                                .as_i64()
                                .map(|version| format!("v{version}"))
                                .unwrap_or_else(|| "unknown".to_string()),
                            if snapshot["verified"].as_bool().unwrap_or(false) {
                                "verified"
                            } else {
                                "UNVERIFIED"
                            }
                        );
                    }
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
                "preserved": preserved_vaults(&database)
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

fn preserved_vaults(database: &Path) -> Vec<(String, u64)> {
    khemnora_core::backup::preserved_vaults(database)
        .into_iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            let size = std::fs::metadata(&path).ok()?.len();
            Some((name, size))
        })
        .collect()
}

/// Pre-migration snapshots next to the vault, each inspected with the vault
/// key so a stale or corrupt file is visible before a user relies on it.
fn pre_migration_backups(database: &Path, key: Option<&[u8; 32]>) -> Vec<serde_json::Value> {
    let Some(parent) = database.parent() else {
        return Vec::new();
    };
    let name = database
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "khemnora.db".to_string());
    let prefix = format!("{name}.pre-migrate-v");
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .map(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with(&prefix) && name.ends_with(".bak")
                })
                .unwrap_or(false)
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let named_version = file_name
                .strip_prefix(&prefix)
                .and_then(|rest| rest.strip_suffix(".bak"))
                .and_then(|version| version.parse::<i64>().ok());
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            let (info, error) = inspect_database_maybe(&path, key);
            serde_json::json!({
                "name": file_name,
                "path": path,
                "size": size,
                "schema_version_from_name": named_version,
                "schema_version": info.as_ref().map(|item| item.schema_version),
                "verified": error.is_none(),
                "error": error,
            })
        })
        .collect()
}

fn sidecar_size(database: &Path, suffix: &str) -> u64 {
    let mut name = database.as_os_str().to_os_string();
    name.push(suffix);
    std::fs::metadata(PathBuf::from(name))
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn main() -> Result<()> {
    // The clap command tree is large and debug builds need far more stack than
    // release builds. Windows gives the main thread 1 MiB by default, which is
    // already marginal for parsing the full tree, so run on a thread with an
    // explicit, generous stack.
    const STACK_SIZE: usize = 16 * 1024 * 1024;
    std::thread::Builder::new()
        .name("khem".to_string())
        .stack_size(STACK_SIZE)
        .spawn(run_cli)
        .map_err(|error| anyhow::anyhow!("cannot start the CLI worker thread: {error}"))?
        .join()
        .map_err(|_| anyhow::anyhow!("the CLI worker thread panicked"))?
}

fn run_cli() -> Result<()> {
    let cli = Cli::parse();
    let mut config = Config::load(cli.vault.clone())?;

    if let Command::Brain(command) = &cli.command {
        if !matches!(command, knowledge_engine_cli::BrainCommand::Ask { .. }) {
            return knowledge_engine_cli::run_brain_engine(&config, command, cli.json);
        }
    }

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
        let backup_label = from
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("backup")
            .to_string();

        // Unresolved critical entries survive the database replacement: read
        // them before the restore and recreate them afterwards.
        let carried: Vec<Notification> = match open_vault_session(&config) {
            Ok((store, _)) => store
                .list_notifications(&NotificationFilter {
                    limit: khemnora_core::MAX_NOTIFICATION_PAGE,
                    ..NotificationFilter::default()
                })
                .map(|entries| {
                    entries
                        .into_iter()
                        .filter(|entry| {
                            entry.severity == NotificationSeverity::Critical
                                && entry.resolved_at.is_none()
                                && entry.dismissed_at.is_none()
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };

        let outcome = match key.as_deref() {
            Some(key) => {
                khemnora_core::backup::restore_database_with_key(&config.database_path(), from, key)
            }
            None => khemnora_core::backup::restore_database(&config.database_path(), from),
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                // The previous vault was rolled back; record the failure there.
                if let Ok((mut store, _)) = open_vault_session(&config) {
                    let _ = store.notify(
                        &NewNotification::new(
                            NotificationCategory::Vault,
                            "vault.restore.failed",
                            NotificationSeverity::Error,
                            "Vault restore failed",
                        )
                        .message(format!("Restore from {backup_label} failed: {error}"))
                        .source("cli")
                        .dedup(format!("vault:restore:{backup_label}:failed"))
                        .metadata("file", &backup_label),
                    );
                }
                return Err(error.into());
            }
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
        let (mut restored_store, _) = open_vault_session(&config)?;
        restored_store.append_audit(
            "cli",
            "vault.restored",
            "vault",
            None,
            serde_json::json!({ "source": from }),
        )?;
        // Critical entries from the replaced vault are recreated in the
        // restored one; the restored database is authoritative afterwards.
        for entry in khemnora_core::notifications::carried_notifications(&carried) {
            let _ = restored_store.notify(&entry);
        }
        let _ = restored_store.notify(
            &NewNotification::new(
                NotificationCategory::Vault,
                "vault.restore.completed",
                NotificationSeverity::Success,
                "Vault restored",
            )
            .message(format!(
                "Restored {backup_label} (schema v{}).",
                outcome.schema_version
            ))
            .source("cli")
            .dedup(format!("vault:restore:{backup_label}:completed"))
            .metadata("file", &backup_label)
            .metadata("schema", outcome.schema_version.to_string()),
        );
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
        Command::Brain(cmd) => {
            knowledge_engine_cli::run_brain_ask(&config, &store, &actor, &cmd, cli.json)?
        }
        Command::Embeddings(cmd) => run_embeddings(&mut store, cmd, &mut config, cli.json)?,
        Command::Generation(cmd) => run_generation(&config, cmd, cli.json)?,
        Command::Knowledge(cmd) => run_knowledge(&mut store, cmd, &actor, &config, cli.json)?,
        Command::Cognitive(cmd) => run_cognitive(&mut store, cmd, &actor, &config, cli.json)?,
        Command::Config => {
            let embedding = EmbeddingPlan::resolve(&config);
            let info = serde_json::json!({
                "vault": &config.vault_dir,
                "database": config.database_path(),
                "actor": actor,
                "schema_version": store.schema_version()?,
                "ai": &config.ai,
                "embedding": embedding,
                "generation": &config.generation,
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
                println!(
                    "generate: {}",
                    khemnora_core::generation::configured_model_path(&config)
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "(no model selected)".to_string())
                );
            }
        }
        Command::Components(action) => match action {
            ComponentsCommand::Status { refresh } => {
                let report = khemnora_core::components::component_status(
                    &mut store,
                    Some(&config),
                    None,
                    refresh,
                )?;
                if cli.json {
                    print_json(&report)?;
                } else {
                    println!(
                        "vault:    {}  schema v{}/v{}",
                        report.vault, report.schema_version, report.latest_schema_version
                    );
                    println!("overall:  {:?}", report.overall);
                    if !report.required_missing.is_empty() {
                        println!("blocked:  {}", report.required_missing.join(", "));
                    }
                    for line in khemnora_core::components::progress_lines(&report) {
                        println!("{line}");
                    }
                    if report.cached {
                        println!("note:     cached; pass --refresh to re-check");
                    }
                }
            }
        },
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
            let file_label = to
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("backup")
                .to_string();
            let outcome = (|| -> Result<u64> {
                let bytes = store.backup(&to)?;
                store.verify_backup(&to)?;
                Ok(bytes)
            })();
            match outcome {
                Ok(bytes) => {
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
                    let _ = store.notify(
                        &NewNotification::new(
                            NotificationCategory::Vault,
                            "vault.backup.completed",
                            NotificationSeverity::Success,
                            "Vault backup completed",
                        )
                        .message(format!(
                            "Backup {file_label} was written and verified ({bytes} bytes)."
                        ))
                        .source("cli")
                        .dedup(format!("vault:backup:{file_label}:completed"))
                        .metadata("file", &file_label)
                        .metadata("bytes", bytes.to_string()),
                    );
                }
                Err(error) => {
                    let _ = store.notify(
                        &NewNotification::new(
                            NotificationCategory::Vault,
                            "vault.backup.failed",
                            NotificationSeverity::Error,
                            "Vault backup failed",
                        )
                        .message(format!("Backup {file_label} was not completed: {error}"))
                        .source("cli")
                        .dedup(format!("vault:backup:{file_label}:failed"))
                        .metadata("file", &file_label),
                    );
                    return Err(error);
                }
            }
        }
        Command::Export {
            to,
            include_archived,
        } => {
            let export = store.export_memories(include_archived)?;
            let text = serde_json::to_string_pretty(&export)?;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&to)
                .with_context(|| {
                    format!(
                        "cannot create {} (an export never overwrites an existing file)",
                        to.display()
                    )
                })?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            let sources: usize = export
                .memories
                .iter()
                .map(|record| record.sources.len())
                .sum();
            if cli.json {
                print_json(&serde_json::json!({
                    "path": to,
                    "memories": export.memories.len(),
                    "documents": export.documents.len(),
                    "sources": sources,
                }))?;
            } else {
                println!(
                    "export: {} ({} memories, {} sources, {} documents)",
                    to.display(),
                    export.memories.len(),
                    sources,
                    export.documents.len()
                );
            }
        }
        Command::Import {
            from,
            skip_invalid,
            dry_run,
        } => {
            let metadata =
                fs::metadata(&from).with_context(|| format!("cannot read {}", from.display()))?;
            if metadata.len() > khemnora_core::MAX_IMPORT_BYTES {
                bail!(
                    "{} is {} bytes, over the {}-byte import limit; use a vault backup instead",
                    from.display(),
                    metadata.len(),
                    khemnora_core::MAX_IMPORT_BYTES
                );
            }
            let text = fs::read_to_string(&from)
                .with_context(|| format!("cannot read {}", from.display()))?;
            let export = MemoryExport::from_json(&text)?;
            let report = store.import_memories(
                &export,
                &ImportOptions {
                    dry_run,
                    skip_invalid,
                },
                &actor,
            )?;
            if cli.json {
                print_json(&report)?;
            } else {
                println!(
                    "import{}{}: {} memories, {} sources, {} revisions, {} entity links, {} memory links",
                    if dry_run { " (dry run)" } else { "" },
                    if dry_run { ", nothing written" } else { "" },
                    report.imported_memories,
                    report.imported_sources,
                    report.imported_revisions,
                    report.imported_entity_links,
                    report.imported_memory_links
                );
                if report.duplicate_memories > 0 {
                    println!("duplicates skipped: {}", report.duplicate_memories);
                }
                if report.imported_documents + report.reused_documents > 0 {
                    println!(
                        "documents: {} created, {} reused",
                        report.imported_documents, report.reused_documents
                    );
                }
                if report.skipped_total > 0 {
                    println!("skipped: {}", report.skipped_total);
                    for skip in &report.skipped {
                        println!("  {}: {}", skip.record, skip.reason);
                    }
                    if report.skipped_total > report.skipped.len() {
                        println!(
                            "  ... {} more not shown",
                            report.skipped_total - report.skipped.len()
                        );
                    }
                }
            }
            if !dry_run {
                // Imported rows are authoritative; derived indexes must catch up.
                let loaded = load_embedder(&config);
                store.reindex(loaded.as_ref())?;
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
            explain,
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
                deduplicate: false,
                diversify: false,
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
                    if explain {
                        for reason in hit.explanation() {
                            println!("   why: {reason}");
                        }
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
        Command::Benchmark {
            dataset,
            corpus,
            mode,
            deduplicate,
            diversify,
            baseline,
            repeat,
            show_misses,
        } => {
            if repeat == 0 || repeat > 10 {
                bail!("--repeat must be between 1 and 10");
            }
            let mode = SearchMode::parse(&mode)
                .ok_or_else(|| anyhow::anyhow!("unknown benchmark mode `{mode}`"))?;
            let benchmark = match dataset {
                Some(path) => {
                    let raw = std::fs::read_to_string(&path)
                        .with_context(|| format!("read benchmark {}", path.display()))?;
                    let value: serde_json::Value = serde_json::from_str(&raw)
                        .with_context(|| format!("parse benchmark {}", path.display()))?;
                    khemnora_core::RetrievalBenchmark::from_json(&value)?
                }
                None => match corpus.as_str() {
                    "v1" | "builtin" | "original" => {
                        khemnora_core::builtin_thai_english_benchmark()
                    }
                    "v2" | "paraphrase" => khemnora_core::builtin_paraphrase_benchmark(),
                    "v3" | "maintenance" => {
                        khemnora_core::builtin_knowledge_maintenance_benchmark()
                    }
                    other => bail!(
                        "unknown built-in corpus `{other}`: expected v1, paraphrase or maintenance"
                    ),
                },
            };
            let loaded = load_embedder(&config);
            let options = khemnora_core::RetrievalBenchmarkOptions {
                deduplicate,
                diversify,
                ..Default::default()
            };
            let mut runs = Vec::with_capacity(repeat);
            for _ in 0..repeat {
                runs.push(khemnora_core::evaluate_retrieval_benchmark_with(
                    &benchmark,
                    loaded.as_ref(),
                    mode,
                    &options,
                )?);
            }
            let report = runs.first().cloned().expect("at least one run");
            let variance = if runs.len() > 1 {
                Some(khemnora_core::retrieval_evaluation::benchmark_variance(
                    &runs,
                )?)
            } else {
                None
            };
            if variance.is_some() && baseline.is_some() {
                eprintln!(
                    "note: --baseline is compared against the first run; check the variance \
                     before claiming a regression"
                );
            }
            if let Some(path) = baseline {
                let raw = std::fs::read_to_string(&path)
                    .with_context(|| format!("read baseline {}", path.display()))?;
                let baseline_report: khemnora_core::RetrievalBenchmarkReport =
                    serde_json::from_str(&raw)
                        .with_context(|| format!("parse baseline {}", path.display()))?;
                let comparison = khemnora_core::retrieval_evaluation::compare_benchmark_reports(
                    &report,
                    &baseline_report,
                    0.01,
                );
                if let Some(reason) = &comparison.incomparable {
                    bail!("baseline is not comparable: {reason}");
                }
                if !comparison.regressions.is_empty() {
                    for regression in &comparison.regressions {
                        match regression.current {
                            Some(current) => eprintln!(
                                "REGRESSION {} {}: {:.4} -> {:.4}",
                                regression.group, regression.metric, regression.baseline, current
                            ),
                            None => eprintln!(
                                "REGRESSION {} {}: group missing (baseline {:.4})",
                                regression.group, regression.metric, regression.baseline
                            ),
                        }
                    }
                    bail!(
                        "{} retrieval regression(s) against {}",
                        comparison.regressions.len(),
                        path.display()
                    );
                }
                eprintln!("baseline: no regressions");
            }
            if cli.json {
                match &variance {
                    Some(variance) => print_json(&serde_json::json!({
                        "runs": runs,
                        "variance": variance,
                    }))?,
                    None => print_json(&report)?,
                }
            } else {
                println!("benchmark: {}  mode: {}", report.benchmark, report.mode);
                if let Some(embedding) = &report.embedding {
                    println!(
                        "embedder: {}  dims: {}  semantic evidence: {}",
                        embedding.model_id, embedding.dimensions, embedding.semantic
                    );
                    if !embedding.semantic {
                        println!(
                            "note: the hashing embedder is lexical; cross-language rows are not \
                             semantic evidence"
                        );
                    }
                }
                println!(
                    "indexing: {:.2} ms  vector storage: {} bytes",
                    report.indexing_latency_ms, report.embedding_storage_bytes
                );
                println!(
                    "queries: {}  with a missed relevant memory: {}",
                    report.overall.queries,
                    report.overall.misses.len()
                );
                if show_misses {
                    for miss in &report.overall.misses {
                        println!(
                            "  miss: {}  [{}]{}",
                            miss.text,
                            miss.reason.as_str(),
                            miss.category
                                .as_deref()
                                .map(|category| format!(" category={category}"))
                                .unwrap_or_default()
                        );
                        for (key, rank) in &miss.relevant_ranks {
                            match rank {
                                Some(rank) => println!("    {key}: rank {rank}"),
                                None => println!("    {key}: not in the top results"),
                            }
                        }
                        if !miss.top_keys.is_empty() {
                            println!("    top: {}", miss.top_keys.join(", "));
                        }
                    }
                    let reasons = report.overall.miss_reasons();
                    if !reasons.is_empty() {
                        let line = reasons
                            .iter()
                            .map(|(reason, count)| format!("{reason} {count}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        println!("  miss reasons: {line}");
                    }
                }
                for (language, metrics) in
                    std::iter::once(("all".to_string(), report.overall)).chain(report.by_language)
                {
                    println!(
                        "{language:<6} recall@5 {:.3}  recall@10 {:.3}  p@5 {:.3}  MRR {:.3}  NDCG@10 {:.3}  context {:.3}  dup {:.3}  {:.2} ms",
                        metrics.recall_at_5,
                        metrics.recall_at_10,
                        metrics.precision_at_5,
                        metrics.mrr,
                        metrics.ndcg_at_10,
                        metrics.context_relevance,
                        metrics.duplicate_retrieval_rate,
                        metrics.mean_latency_ms
                    );
                }
                if let Some(variance) = &variance {
                    println!();
                    println!("variance over {} runs:", variance.runs);
                    let line =
                        |name: &str, spread: &khemnora_core::retrieval_evaluation::MetricSpread| {
                            println!(
                                "  {name:<12} min {:.3}  mean {:.3}  max {:.3}  spread {:.3}",
                                spread.min,
                                spread.mean,
                                spread.max,
                                spread.spread()
                            );
                        };
                    line("recall@10", &variance.overall_recall_at_10);
                    line("MRR", &variance.overall_mrr);
                    line("NDCG@10", &variance.overall_ndcg_at_10);
                    line("dup rate", &variance.overall_duplicate_retrieval_rate);
                    for (group, spread) in &variance.by_language_recall_at_10 {
                        println!(
                            "  {:<12} recall@10 min {:.3}  mean {:.3}  max {:.3}",
                            group, spread.min, spread.mean, spread.max
                        );
                    }
                    if !variance.is_stable() {
                        println!(
                            "note: this embedder is not deterministic across runs; treat small \
                             differences as noise, not as a model improvement"
                        );
                    }
                }
            }
        }
        Command::Mcp => {
            let permissions = match std::env::var("KHEMNORA_MCP_CAPABILITIES") {
                Ok(value) => khemnora_core::security::PermissionPolicy::from_csv(&value)?,
                Err(_) => khemnora_core::security::PermissionPolicy::allow_all(),
            };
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
                    // Load the optional embedding model only after the
                    // connection is authorized.
                    let loaded = load_embedder(&config);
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
                    let loaded = load_embedder(&config);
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
        Command::Notif(cmd) => run_notif(&mut store, cmd, cli.json)?,
    }

    Ok(())
}

fn run_phase<T>(
    json: bool,
    index: usize,
    total: usize,
    label: &str,
    action: impl FnOnce() -> Result<T>,
    describe: impl FnOnce(&T) -> String,
) -> Result<T> {
    use std::io::Write;
    if !json {
        print!("[{index}/{total}] {label} ... ");
        let _ = std::io::stdout().flush();
    }
    match action() {
        Ok(value) => {
            if !json {
                println!("{}", describe(&value));
            }
            Ok(value)
        }
        Err(error) => {
            if !json {
                println!("failed: {error}");
            }
            Err(error)
        }
    }
}

fn initialize_vault(config: &Config, json: bool) -> Result<()> {
    let database = config.database_path();
    if database.is_file() {
        let (mut store, _vault) = run_phase(
            json,
            1,
            3,
            "open existing vault",
            || open_vault_session(config),
            |(store, _)| {
                format!(
                    "schema v{}, {}",
                    store.schema_version().unwrap_or(0),
                    if store.is_encrypted() {
                        "encrypted"
                    } else {
                        "plaintext"
                    }
                )
            },
        )?;
        let outcome = run_phase(
            json,
            2,
            3,
            "schema migrations",
            || Ok(store.migrate()?),
            |outcome| {
                format!(
                    "applied {:?}, schema v{}",
                    outcome.applied, outcome.current_version
                )
            },
        )?;
        let report = run_phase(
            json,
            3,
            3,
            "runtime components",
            || {
                Ok(khemnora_core::components::component_status(
                    &mut store,
                    Some(config),
                    None,
                    false,
                )?)
            },
            |report| format!("overall {:?}", report.overall),
        )?;
        let encrypted = store.is_encrypted();
        if json {
            print_json(&serde_json::json!({
                "vault": config.vault_dir,
                "database": database,
                "applied_migrations": outcome.applied,
                "schema_version": outcome.current_version,
                "encrypted": encrypted,
                "components": report,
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
    let created = run_phase(
        json,
        1,
        4,
        "vault directory and key envelope",
        || {
            config.save()?;
            // Headless creation follows the same rule as unlocking: an
            // explicit master key in the environment replaces the OS
            // credential store. Tests use this to stay independent of the
            // machine's credential state.
            match std::env::var(khemnora_core::vault::MASTER_KEY_ENV) {
                Ok(value) if !value.trim().is_empty() => {
                    let master = khemnora_core::vault::VaultSecret::from_hex(&value)?;
                    Ok(khemnora_core::vault::Vault::create_with_master(
                        &config.vault_dir,
                        &master,
                        "environment",
                    )?)
                }
                _ => Ok(khemnora_core::vault::Vault::create(&config.vault_dir)?),
            }
        },
        |_| format!("{}", config.vault_dir.display()),
    )?;
    let mut store = run_phase(
        json,
        2,
        4,
        "database",
        || Ok(created.vault.open_store(&database)?),
        |store| {
            format!(
                "{} schema v{}",
                database.display(),
                store.schema_version().unwrap_or(0)
            )
        },
    )?;
    let outcome = run_phase(
        json,
        3,
        4,
        "schema migrations",
        || Ok(store.migrate()?),
        |outcome| {
            format!(
                "applied {:?}, schema v{}",
                outcome.applied, outcome.current_version
            )
        },
    )?;
    let report = run_phase(
        json,
        4,
        4,
        "runtime components",
        || {
            Ok(khemnora_core::components::component_status(
                &mut store,
                Some(config),
                None,
                false,
            )?)
        },
        |report| format!("overall {:?}", report.overall),
    )?;
    if json {
        print_json(&serde_json::json!({
            "vault": config.vault_dir,
            "database": database,
            "applied_migrations": outcome.applied,
            "schema_version": outcome.current_version,
            "encrypted": true,
            "recovery_key": created.recovery_key,
            "components": report,
        }))?;
    } else {
        println!("vault:     {}", config.vault_dir.display());
        println!("database:  {}", database.display());
        println!("schema:    v{}", outcome.current_version);
        println!("encryption: encrypted (SQLCipher-compatible, SQLite3 Multiple Ciphers)");
        println!("status:    initialized");
        println!("components: {:?}", report.overall);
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
    if !database.is_file() && !envelope {
        bail!(
            "vault not initialized at {}.\nRun `khem init` first.",
            config.vault_dir.display()
        );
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
            let master = std::env::var(khemnora_core::vault::MASTER_KEY_ENV)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map(|value| khemnora_core::vault::VaultSecret::from_hex(&value))
                .transpose()?;
            let outcome = vault::encrypt_existing_vault(directory, master.as_ref())?;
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
            if std::env::var(khemnora_core::vault::MASTER_KEY_ENV)
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
            {
                bail!(
                    "the master key is managed by {}; rotation cannot replace an external key.\n\
                     Unset it to use the OS credential store, or rotate the external key yourself.",
                    khemnora_core::vault::MASTER_KEY_ENV
                );
            }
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

/// Download a model file with a compact progress line on stderr and one
/// durable notification that is updated, never duplicated, as it advances.
fn download_with_progress(
    store: &mut Store,
    url: &str,
    destination: &Path,
    quiet: bool,
) -> Result<PathBuf> {
    use khemnora_core::embedding_model::download_model;

    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("model")
        .to_string();
    let mut notice = ModelDownloadNotice::new(&file_name);
    notice.start(store);

    let mut last_reported = 0u64;
    let mut reporter = |done: u64, total: Option<u64>| {
        if !quiet && done.saturating_sub(last_reported) >= 16 * 1024 * 1024 {
            last_reported = done;
            match total {
                Some(total) if total > 0 => eprint!(
                    "\r  downloaded {:.1} / {:.1} MiB",
                    done as f64 / 1e6,
                    total as f64 / 1e6
                ),
                _ => eprint!("\r  downloaded {:.1} MiB", done as f64 / 1e6),
            }
        }
        notice.report(store, done, total);
    };
    let result = download_model(url, destination, &mut reporter);
    if !quiet {
        eprintln!();
    }
    notice.close(store);
    match result {
        Ok(path) => {
            notice.succeeded(
                store,
                format!("{file_name} is ready. Activate it with `khem embeddings init`."),
            );
            Ok(path)
        }
        Err(error) => {
            notice.failed(store, format!("{file_name} was not downloaded: {error}"));
            Err(error.into())
        }
    }
}

fn human_size(bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) => {
            let mib = bytes as f64 / (1024.0 * 1024.0);
            if mib >= 1024.0 {
                format!("{:.1} GiB", mib / 1024.0)
            } else {
                format!("{mib:.1} MiB")
            }
        }
        None => "size unknown".to_string(),
    }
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
        EmbeddingsCommand::Capability => {
            let capability = khemnora_core::embedding_capability(config);
            if json {
                print_json(&capability)?;
            } else {
                println!("model:       {}", capability.model);
                println!(
                    "file:        {}",
                    capability.file.as_deref().unwrap_or("(none)")
                );
                println!("installed:   {}", capability.installed);
                println!(
                    "architecture: {}",
                    capability.architecture.as_deref().unwrap_or("(unknown)")
                );
                println!(
                    "compatible:  {}",
                    capability
                        .compatible
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "unknown".to_string())
                );
                println!("multilingual: {}", capability.multilingual);
                println!("query prefix:    {:?}", capability.query_prefix);
                println!("document prefix: {:?}", capability.document_prefix);
                println!(
                    "dimensions:  {}",
                    capability
                        .dimensions
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "(unknown)".to_string())
                );
                println!("detail:      {}", capability.detail);
                println!("next step:   {}", capability.next_step);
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
                            download_with_progress(store, source, &local, json)?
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
            let path = download_with_progress(store, &url, &destination, json)?;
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
        EmbeddingsCommand::Recommend { feature, limit } => {
            let feature = ModelFeature::parse(&feature).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown feature `{feature}`; use embedding, text_generation or reranking"
                )
            })?;
            let client = HfClient::from_user_identity()?;
            let recommendation = client.recommend(feature, limit)?;
            if json {
                print_json(&recommendation)?;
            } else {
                println!("feature:   {}", recommendation.feature.as_str());
                println!("identity:  {}", recommendation.identity.source);
                println!(
                    "hardware:  {} {} / {} CPUs{}",
                    recommendation.hardware.os,
                    recommendation.hardware.arch,
                    recommendation.hardware.cpus,
                    recommendation
                        .hardware
                        .total_memory_bytes
                        .map(|bytes| format!(
                            " / {:.1} GiB RAM",
                            bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                        ))
                        .unwrap_or_default()
                );
                if !recommendation.installed.is_empty() {
                    println!("installed: {}", recommendation.installed.join(", "));
                }
                println!("{}", recommendation.explanation);
                for (index, assessment) in recommendation.models.iter().enumerate() {
                    println!();
                    println!(
                        "{}. {}  [{}]",
                        index + 1,
                        assessment.model.id,
                        assessment.compatibility.as_str()
                    );
                    if let Some(description) = &assessment.model.description {
                        println!("   {description}");
                    }
                    println!("   {}", assessment.reason);
                    if let Some(file) = assessment.model.primary_gguf() {
                        println!("   file: {} ({})", file.name, human_size(file.size));
                        println!(
                            "   download: khem embeddings download {} --file {} --yes",
                            assessment.model.id, file.name
                        );
                    }
                    if let Some(memory) = assessment.estimated_memory_bytes {
                        println!(
                            "   estimated memory: {} (estimate)",
                            human_size(Some(memory))
                        );
                    }
                    if assessment.fits_memory == Some(false) {
                        println!("   note: may not fit comfortably in this machine's memory");
                    }
                    if let Some(license) = &assessment.model.license {
                        println!("   license: {license}");
                    }
                }
            }
        }
        EmbeddingsCommand::Search { query, limit } => {
            let client = HfClient::from_user_identity()?;
            let models = client.search(&query, limit)?;
            if json {
                print_json(&models)?;
            } else if models.is_empty() {
                println!("no models found");
            } else {
                for model in &models {
                    println!(
                        "{}  downloads {}  likes {}",
                        model.id, model.downloads, model.likes
                    );
                    if let Some(task) = &model.pipeline_tag {
                        println!("   task: {task}");
                    }
                    if model.gated || model.private {
                        println!("   access: requires your own Hugging Face account");
                    }
                }
            }
        }
        EmbeddingsCommand::Show { repo } => {
            let client = HfClient::from_user_identity()?;
            let model = client.details(&repo)?;
            if json {
                print_json(&model)?;
            } else {
                println!("model:     {}", model.id);
                println!("author:    {}", model.author.clone().unwrap_or_default());
                println!(
                    "task:      {}",
                    model
                        .pipeline_tag
                        .clone()
                        .unwrap_or_else(|| "unknown".to_string())
                );
                println!(
                    "license:   {}",
                    model
                        .license
                        .clone()
                        .unwrap_or_else(|| "unknown".to_string())
                );
                println!("downloads: {}", model.downloads);
                if let Some(description) = &model.description {
                    println!("about:     {description}");
                }
                if model.gated || model.private {
                    println!("access:    requires your own Hugging Face account");
                }
                println!("files:");
                for file in &model.files {
                    if file.name.to_ascii_lowercase().ends_with(".gguf") {
                        println!("  {}  {}", file.name, human_size(file.size));
                    }
                }
            }
        }
        EmbeddingsCommand::Auth { action } => match action {
            HfAuthCommand::Status => {
                let identity = hf_identity_status()?;
                if json {
                    print_json(&identity)?;
                } else {
                    println!(
                        "Hugging Face identity: {}",
                        if identity.connected {
                            "your connected account"
                        } else {
                            "anonymous (public models only)"
                        }
                    );
                }
            }
            HfAuthCommand::Connect { token_file } => {
                let token = match token_file {
                    Some(path) => fs::read_to_string(&path)
                        .with_context(|| format!("cannot read {}", path.display()))?,
                    None => {
                        if std::io::stdin().is_terminal() {
                            rpassword::prompt_password("Paste your Hugging Face token (hidden): ")?
                        } else {
                            let mut line = String::new();
                            std::io::stdin().read_line(&mut line)?;
                            line
                        }
                    }
                };
                let identity = hf_connect_user(&token)?;
                if json {
                    print_json(&identity)?;
                } else {
                    println!(
                        "connected: your Hugging Face identity is stored in the OS credential store"
                    );
                }
            }
            HfAuthCommand::Disconnect => {
                let identity = hf_disconnect_user()?;
                if json {
                    print_json(&identity)?;
                } else {
                    println!("disconnected: downloads use anonymous access again");
                }
            }
        },
        EmbeddingsCommand::Hardware => {
            let hardware = khemnora_core::hardware_profile();
            if json {
                print_json(&hardware)?;
            } else {
                println!("platform:    {} {}", hardware.os, hardware.arch);
                println!(
                    "cpu:         {} ({} logical cores)",
                    hardware
                        .cpu
                        .clone()
                        .unwrap_or_else(|| "unknown".to_string()),
                    hardware.cpus
                );
                println!(
                    "memory:      {}{}",
                    human_size(hardware.total_memory_bytes),
                    hardware
                        .available_memory_bytes
                        .map(|bytes| format!(" ({} available)", human_size(Some(bytes))))
                        .unwrap_or_default()
                );
                if hardware.gpus.is_empty() {
                    println!("gpu:         not detected");
                } else {
                    for gpu in &hardware.gpus {
                        println!(
                            "gpu:         {} ({}){}",
                            gpu.name,
                            gpu.vendor
                                .clone()
                                .unwrap_or_else(|| "vendor unknown".to_string()),
                            gpu.vram_bytes
                                .map(|bytes| format!(", {} VRAM", human_size(Some(bytes))))
                                .unwrap_or_default()
                        );
                    }
                }
                println!(
                    "acceleration: {} (gpu usable: {})",
                    hardware.acceleration, hardware.gpu_usable
                );
                if hardware.acceleration == "cpu" && !hardware.gpus.is_empty() {
                    println!("note:        this build is CPU-only; the detected GPU is not used.");
                }
                if let Some(note) = khemnora_core::acceleration_note() {
                    println!("readiness:   {note}");
                }
            }
        }
        EmbeddingsCommand::Verify { path } => {
            use khemnora_core::neural::{NeuralConfig, Pooling};
            let plan = EmbeddingPlan::resolve(config);
            let target = match path {
                Some(path) => path,
                None => plan
                    .model_path
                    .clone()
                    .filter(|path| path.is_file())
                    .or_else(|| {
                        khemnora_core::embedding_model::installed_models(config)
                            .into_iter()
                            .next()
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "no model is installed to verify; run `khem embeddings recommend`"
                        )
                    })?,
            };
            if !target.is_file() {
                bail!("model file not found: {}", target.display());
            }
            let neural_config = NeuralConfig {
                max_tokens: plan.max_tokens,
                threads: plan.threads,
                gpu_layers: plan.gpu_layers,
                pooling: plan.pooling.as_deref().and_then(Pooling::from_name),
                expected_dimensions: plan.dimensions,
            };
            let evidence = khemnora_core::verify_embedding_model(
                &target,
                &neural_config,
                &plan.query_prefix,
                &plan.document_prefix,
            );
            if json {
                print_json(&evidence)?;
            } else {
                println!("model:      {}", evidence.model_file);
                println!("status:     {}", evidence.status.as_str());
                if let Some(dimensions) = evidence.dimensions {
                    println!("dimensions: {dimensions}");
                }
                println!("backend:    {}", evidence.backend_version);
                println!("detail:     {}", evidence.detail);
                println!("elapsed:    {} ms", evidence.elapsed_ms);
            }
            if evidence.status == khemnora_core::RuntimeStatus::LoadFailed {
                bail!("the model failed to load");
            }
        }
        EmbeddingsCommand::Download { repo, file, yes } => {
            let client = HfClient::from_user_identity()?;
            let details = client.details(&repo)?;
            let chosen = match file.as_deref() {
                Some(name) => details
                    .files
                    .iter()
                    .find(|candidate| candidate.name == name)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("`{name}` is not a file in {repo}"))?,
                None => details
                    .primary_gguf()
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("{repo} publishes no GGUF file"))?,
            };
            let identity = hf_identity_status()?;
            println!("model:    {}", details.id);
            println!("file:     {}", chosen.name);
            println!("size:     {}", human_size(chosen.size));
            println!(
                "identity: {}",
                if identity.connected {
                    "your Hugging Face account"
                } else {
                    "anonymous (public access)"
                }
            );
            if details.gated || details.private {
                println!(
                    "access:   gated or private; connect your own account if the download is refused"
                );
            }
            if !yes {
                bail!(
                    "nothing was downloaded.\nRe-run with `--yes` to download {}.",
                    chosen.name
                );
            }
            let file_name = chosen.name.rsplit('/').next().unwrap_or("model.gguf");
            let mut notice = ModelDownloadNotice::new(file_name);
            notice.start(store);
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let pause = std::sync::atomic::AtomicBool::new(false);
            let control = khemnora_core::model_hub::DownloadControl::new(&cancel, &pause);
            let mut reporter = |done: u64, total: Option<u64>| {
                notice.report(store, done, total);
            };
            let result = client.download(
                config,
                &repo,
                &chosen.name,
                chosen.sha256.as_deref(),
                &control,
                &mut reporter,
            );
            notice.close(store);
            match result {
                Ok(khemnora_core::model_hub::DownloadOutcome::Completed(outcome)) => {
                    notice.succeeded(
                        store,
                        format!(
                            "{file_name} downloaded and verified ({}).",
                            human_size(Some(outcome.bytes))
                        ),
                    );
                    if json {
                        print_json(&outcome)?;
                    } else {
                        println!("downloaded: {}", outcome.path.display());
                        println!("sha256:     {}", outcome.sha256);
                        println!("integrity:  {:?}", outcome.integrity);
                        if outcome.resumed_from > 0 {
                            println!(
                                "resumed:    {} bytes from a partial file",
                                outcome.resumed_from
                            );
                        }
                        println!(
                            "next:       khem embeddings init --path {}",
                            outcome.path.display()
                        );
                    }
                }
                Ok(other) => {
                    notice.failed(store, format!("{file_name} did not complete: {other:?}"));
                    bail!("the download did not complete; run the command again to resume");
                }
                Err(error) => {
                    notice.failed(store, format!("{file_name} was not downloaded: {error}"));
                    return Err(error.into());
                }
            }
        }
    }
    Ok(())
}

/// Model file selected for generation: explicit path, environment override,
/// then `[generation]` configuration. Never guesses among installed files.
fn configured_generation_model(config: &Config) -> Option<PathBuf> {
    khemnora_core::generation::configured_model_path(config)
}

fn generation_model_path(config: &Config, explicit: Option<PathBuf>) -> Result<PathBuf> {
    match explicit.or_else(|| configured_generation_model(config)) {
        Some(path) if path.is_file() => Ok(path),
        Some(path) => bail!("generation model not found at {}", path.display()),
        None => bail!(
            "no generation model selected.\n\
             Pass --path <file.gguf> or set `model_path` in the [generation] section of config.toml."
        ),
    }
}

fn read_generation_prompt(prompt: Option<String>, file: Option<PathBuf>) -> Result<String> {
    match (prompt, file) {
        (Some(text), _) => Ok(text),
        (None, Some(path)) => Ok(fs::read_to_string(&path)
            .with_context(|| format!("cannot read prompt file {}", path.display()))?),
        (None, None) => {
            if std::io::stdin().is_terminal() {
                bail!("pass PROMPT, --prompt-file or pipe text on stdin");
            }
            let mut buffer = String::new();
            std::io::stdin().read_to_string(&mut buffer)?;
            Ok(buffer)
        }
    }
}

fn run_generation(config: &Config, command: GenerationCommand, json: bool) -> Result<()> {
    use khemnora_core::generation::{generate_text, CancelToken, GenerationFinish};
    use khemnora_core::model_runtime::{generation_runtime_status, load_generation_evidence};

    match command {
        GenerationCommand::Status { path } => {
            let hardware = khemnora_core::hardware_profile();
            let configured = path.or_else(|| configured_generation_model(config));
            let evidence = configured.as_deref().and_then(load_generation_evidence);
            let installed: Vec<serde_json::Value> =
                khemnora_core::embedding_model::installed_models(config)
                    .into_iter()
                    .map(|path| {
                        serde_json::json!({
                            "path": path,
                            "generation_status": generation_runtime_status(&path).as_str(),
                        })
                    })
                    .collect();
            if json {
                print_json(&serde_json::json!({
                    "backend": khemnora_core::backend_version(),
                    "hardware": hardware,
                    "model": configured,
                    "evidence": evidence,
                    "installed": installed,
                    "config": &config.generation,
                }))?;
            } else {
                println!("backend:    {}", khemnora_core::backend_version());
                println!(
                    "hardware:   {} {}, acceleration {}, gpu usable {}",
                    hardware.os, hardware.arch, hardware.acceleration, hardware.gpu_usable
                );
                println!(
                    "model:      {}",
                    configured
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "(none selected)".to_string())
                );
                match &evidence {
                    Some(evidence) => {
                        println!("status:     {}", evidence.status.as_str());
                        if let Some(tokens) = evidence.generated_tokens {
                            println!("last run:   {tokens} tokens");
                        }
                        if let Some(context) = evidence.context_length {
                            println!("context:    {context} tokens");
                        }
                        println!("detail:     {}", evidence.detail);
                        println!("checked:    {}", evidence.checked_at);
                    }
                    None => println!(
                        "status:     no generation evidence (run `khem generation verify`)"
                    ),
                }
                if installed.is_empty() {
                    println!("installed:  (none)");
                } else {
                    for entry in &installed {
                        println!(
                            "installed:  {} [{}]",
                            entry["path"].as_str().unwrap_or_default(),
                            entry["generation_status"].as_str().unwrap_or_default()
                        );
                    }
                }
            }
        }
        GenerationCommand::Run {
            prompt,
            prompt_file,
            path,
            max_tokens,
            context,
            temperature,
            top_k,
            top_p,
            repeat_penalty,
            seed,
            stop,
            no_chat_template,
            no_stream,
            timeout_ms,
        } => {
            let prompt = read_generation_prompt(prompt, prompt_file)?;
            if prompt.trim().is_empty() {
                bail!("the prompt is empty");
            }
            let mut generation = config.generation.clone();
            if let Some(value) = max_tokens {
                generation.max_tokens = value;
            }
            if let Some(value) = context {
                generation.context_length = value;
            }
            if let Some(value) = temperature {
                generation.temperature = value;
            }
            if let Some(value) = top_k {
                generation.top_k = value;
            }
            if let Some(value) = top_p {
                generation.top_p = value;
            }
            if let Some(value) = repeat_penalty {
                generation.repeat_penalty = value;
            }
            if let Some(value) = seed {
                generation.seed = value;
            }
            if !stop.is_empty() {
                generation.stop = stop;
            }
            if no_chat_template {
                generation.chat_template = false;
            }
            generation
                .validate()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            if generation.gpu_layers > 0 && khemnora_core::acceleration_backend() == "cpu" {
                eprintln!(
                    "note: gpu_layers={} has no effect: this build is CPU-only",
                    generation.gpu_layers
                );
            }
            let model = generation_model_path(config, path)?;
            let cancel = CancelToken::new();
            if let Some(millis) = timeout_ms {
                let cancel = cancel.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(millis));
                    cancel.cancel();
                });
            }
            if json || no_stream {
                let mut collected = String::new();
                let outcome =
                    generate_text(&model, &prompt, &generation, Some(&cancel), |chunk| {
                        collected.push_str(chunk)
                    })?;
                if json {
                    print_json(&serde_json::json!({
                        "model": model,
                        "outcome": outcome,
                    }))?;
                } else {
                    print!("{}", outcome.text);
                    if !outcome.text.ends_with('\n') {
                        println!();
                    }
                }
                if outcome.finish == GenerationFinish::Cancelled {
                    eprintln!("cancelled after {} tokens", outcome.generated_tokens);
                }
            } else {
                let mut stdout = std::io::stdout();
                let outcome =
                    generate_text(&model, &prompt, &generation, Some(&cancel), |chunk| {
                        let _ = stdout.write_all(chunk.as_bytes());
                        let _ = stdout.flush();
                    })?;
                println!();
                eprintln!(
                    "[{}: {} tokens in {} ms, context {}, prompt {}{}]",
                    outcome.finish.as_str(),
                    outcome.generated_tokens,
                    outcome.elapsed_ms,
                    outcome.context_length,
                    outcome.prompt_tokens,
                    if outcome.prompt_tokens_dropped > 0 {
                        format!(
                            " ({} dropped from the middle)",
                            outcome.prompt_tokens_dropped
                        )
                    } else {
                        String::new()
                    }
                );
            }
        }
        GenerationCommand::Verify { path } => {
            let model = generation_model_path(config, path)?;
            let evidence = khemnora_core::verify_generation_model(&model, &config.generation);
            if json {
                print_json(&evidence)?;
            } else {
                println!("model:      {}", evidence.model_file);
                println!("task:       {}", evidence.task);
                println!("status:     {}", evidence.status.as_str());
                if let Some(tokens) = evidence.generated_tokens {
                    println!("generated:  {tokens} tokens");
                }
                if let Some(context) = evidence.context_length {
                    println!("context:    {context} tokens");
                }
                println!("backend:    {}", evidence.backend_version);
                println!("detail:     {}", evidence.detail);
                println!("elapsed:    {} ms", evidence.elapsed_ms);
            }
            if evidence.status != khemnora_core::RuntimeStatus::InferenceVerified {
                bail!("generation inference was not verified: {}", evidence.detail);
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

fn print_notification(notification: &Notification) {
    let state = if notification.dismissed_at.is_some() {
        "dismissed"
    } else if notification.resolved_at.is_some() {
        "resolved"
    } else if notification.read_at.is_some() {
        "read"
    } else {
        "unread"
    };
    println!(
        "{}  [{}] {}  {}  ({state})",
        notification.created_at,
        notification.severity.as_str(),
        notification.category.as_str(),
        notification.title
    );
    if !notification.message.is_empty() {
        println!("   {}", notification.message);
    }
    println!("   id {}", notification.id);
    if let Some(target) = &notification.target {
        println!("   target {}", target.as_str());
    }
    if notification.occurrences > 1 {
        println!("   occurrences {}", notification.occurrences);
    }
}

fn run_notif(store: &mut Store, cmd: NotifCommand, json: bool) -> Result<()> {
    match cmd {
        NotifCommand::List {
            unread,
            important,
            category,
            limit,
            offset,
        } => {
            let category =
                match category.as_deref() {
                    Some(value) => Some(NotificationCategory::parse(value).ok_or_else(|| {
                        anyhow::anyhow!("unknown notification category `{value}`")
                    })?),
                    None => None,
                };
            let entries = store.list_notifications(&NotificationFilter {
                unread_only: unread,
                important_only: important,
                category,
                limit,
                offset,
                ..NotificationFilter::default()
            })?;
            if json {
                print_json(&entries)?;
            } else if entries.is_empty() {
                println!("no notifications");
            } else {
                for entry in &entries {
                    print_notification(entry);
                }
            }
        }
        NotifCommand::Summary => {
            let summary = store.notification_summary()?;
            if json {
                print_json(&summary)?;
            } else {
                println!("unread:    {}", summary.unread);
                println!("important: {}", summary.important_unread);
                println!("critical:  {}", summary.critical_unread);
                println!("active:    {}", summary.active);
            }
        }
        NotifCommand::Read { id, unread } => {
            let entry = store.set_notification_read(&id, !unread)?;
            if json {
                print_json(&entry)?;
            } else {
                print_notification(&entry);
            }
        }
        NotifCommand::ReadAll => {
            let count = store.mark_all_notifications_read()?;
            if json {
                print_json(&serde_json::json!({ "marked_read": count }))?;
            } else {
                println!("marked {count} notification(s) read");
            }
        }
        NotifCommand::Dismiss { id } => {
            let entry = store.dismiss_notification(&id)?;
            if json {
                print_json(&entry)?;
            } else {
                print_notification(&entry);
            }
        }
        NotifCommand::Restore { id } => {
            let entry = store.restore_notification(&id)?;
            if json {
                print_json(&entry)?;
            } else {
                print_notification(&entry);
            }
        }
        NotifCommand::Resolve { id, reopen } => {
            let entry = store.resolve_notification(&id, !reopen)?;
            if json {
                print_json(&entry)?;
            } else {
                print_notification(&entry);
            }
        }
        NotifCommand::Clear { older_than_days } => {
            let count = store.clear_notifications(older_than_days)?;
            if json {
                print_json(&serde_json::json!({ "removed": count }))?;
            } else {
                println!("removed {count} notification(s)");
            }
        }
        NotifCommand::Expire => {
            let count = store.expire_notifications()?;
            if json {
                print_json(&serde_json::json!({ "expired": count }))?;
            } else {
                println!("expired {count} notification(s)");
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
            expected_revision,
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
            let memory = match expected_revision {
                Some(expected) => store.update_memory_checked(&id, &patch, expected, actor)?,
                None => store.update_memory(&id, &patch, actor)?,
            };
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
    // Status is useful precisely when no provider resolves, so answer it
    // before the hard requirement below.
    if matches!(&cmd, AiCommand::Provider) {
        let model_path = khemnora_core::generation::configured_model_path(config);
        match provider_for_vault(config) {
            Ok(provider) => {
                if json {
                    print_json(&serde_json::json!({
                        "available": true,
                        "provider": provider.name(),
                        "model": provider.model(),
                        "model_path": model_path,
                    }))?;
                } else {
                    println!("provider: {}", provider.name());
                    println!("model:    {}", provider.model());
                    if let Some(path) = model_path {
                        println!("path:     {}", path.display());
                    }
                }
            }
            Err(error) => {
                if json {
                    print_json(&serde_json::json!({
                        "available": false,
                        "provider": null,
                        "model": null,
                        "model_path": model_path,
                        "reason": error.to_string(),
                    }))?;
                } else {
                    println!("provider: none");
                    println!("reason:   {error}");
                }
            }
        }
        return Ok(());
    }
    let provider = provider_for_vault(config)?;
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
        AiCommand::Enrich { id, apply } => {
            let memory = store
                .get_memory(&id)?
                .with_context(|| format!("memory {id} not found"))?;
            let related = related_memories(store, &memory, 5)?;
            let enrichment = enrich_memory(provider.as_ref(), &memory, &related)?;
            if apply {
                let mut patch = MemoryPatch {
                    change_note: Some("AI enrichment (reviewed)".to_string()),
                    ..Default::default()
                };
                if let Some(content) = &enrichment.improved_content {
                    patch.content = Some(content.clone());
                }
                if let Some(summary) = &enrichment.summary {
                    patch.abstraction = Some(summary.clone());
                }
                if !enrichment.suggested_tags.is_empty() {
                    let mut tags = memory.tags.clone();
                    for tag in &enrichment.suggested_tags {
                        if !tags.iter().any(|existing| existing == tag) {
                            tags.push(tag.clone());
                        }
                    }
                    patch.tags = Some(tags);
                }
                if patch.is_empty() {
                    println!("nothing to apply");
                } else {
                    let updated = store.update_memory(&id, &patch, actor)?;
                    println!("applied as revision {} of {}", updated.revision, updated.id);
                }
            }
            if json {
                print_json(&enrichment)?;
            } else {
                println!("model:     {}", enrichment.model);
                if let Some(content) = &enrichment.improved_content {
                    println!("improved:  {content}");
                }
                if let Some(summary) = &enrichment.summary {
                    println!("summary:   {summary}");
                }
                if let Some(kind) = enrichment.suggested_kind {
                    println!("kind:      {kind} (advisory; use the edit form to change it)");
                }
                if !enrichment.suggested_tags.is_empty() {
                    println!("tags:      {}", enrichment.suggested_tags.join(", "));
                }
                for entity in &enrichment.entities {
                    println!("entity:    {} ({})", entity.name, entity.entity_type);
                }
                for fact in &enrichment.key_facts {
                    let origin = match fact.origin {
                        khemnora_core::FactOrigin::Source => "source",
                        khemnora_core::FactOrigin::Model => "model",
                    };
                    println!("fact [{origin}]: {}", fact.statement);
                }
                for question in &enrichment.missing_context {
                    println!("missing:   {question}");
                }
                for duplicate in &enrichment.possible_duplicates {
                    println!("overlap:   {} ({})", duplicate.memory_id, duplicate.overlap);
                }
                if !apply {
                    println!(
                        "review only: rerun with --apply to save the content, summary and tags"
                    );
                }
            }
        }
        AiCommand::ExtractKnowledge {
            content,
            content_file,
            save,
        } => {
            let text = read_content(content, content_file)?;
            let extraction = extract_structured_knowledge(provider.as_ref(), &text)?;
            let mut created = Vec::new();
            if save {
                created = persist_extraction(store, &extraction, actor)?;
            }
            if json {
                print_json(&serde_json::json!({
                    "extraction": extraction,
                    "created": created,
                }))?;
            } else {
                println!("model:   {}", extraction.model);
                if !extraction.summary.is_empty() {
                    println!("summary: {}", extraction.summary);
                }
                for fact in &extraction.key_facts {
                    let origin = match fact.origin {
                        khemnora_core::FactOrigin::Source => "source",
                        khemnora_core::FactOrigin::Model => "model",
                    };
                    println!("fact [{origin}]: {}", fact.statement);
                }
                for entity in &extraction.entities {
                    println!("entity:  {} ({})", entity.name, entity.entity_type);
                }
                if !extraction.concepts.is_empty() {
                    println!("concepts: {}", extraction.concepts.join(", "));
                }
                for relationship in &extraction.relationships {
                    println!(
                        "relation: {} -[{}]-> {}",
                        relationship.from, relationship.relation, relationship.to
                    );
                }
                if !extraction.suggested_tags.is_empty() {
                    println!("tags:    {}", extraction.suggested_tags.join(", "));
                }
                for suggested in &extraction.suggested_memories {
                    println!(
                        "memory [{}]: {} (confidence {:.2})",
                        suggested.kind, suggested.content, suggested.confidence
                    );
                }
                if save {
                    println!("stored {} suggested memories", created.len());
                } else {
                    println!("nothing saved: rerun with --save to store the suggested memories");
                }
            }
        }
        AiCommand::SummarizeCollection {
            ids,
            tag,
            limit,
            batch_chars,
            save,
        } => {
            let memories: Vec<Memory> = if ids.is_empty() {
                store.list_memories(&MemoryFilter {
                    tag,
                    limit,
                    ..Default::default()
                })?
            } else {
                let mut memories = Vec::new();
                for id in &ids {
                    memories.push(
                        store
                            .get_memory(id)?
                            .with_context(|| format!("memory {id} not found"))?,
                    );
                }
                memories
            };
            let options = SummaryOptions {
                batch_chars,
                ..Default::default()
            };
            let summary = summarize_memories(provider.as_ref(), &memories, &options, None)?;
            let saved = if save {
                let mut new = NewMemory::new(MemoryKind::Semantic, summary.summary.clone());
                new.tags = vec!["ai-summary".to_string()];
                new.verification = VerificationStatus::AiGenerated;
                new.metadata = serde_json::json!({
                    "origin": "ai_summary",
                    "model": summary.model,
                    "source_ids": summary.included_ids,
                });
                Some(store.create_memory(&new, actor)?)
            } else {
                None
            };
            if json {
                print_json(&serde_json::json!({ "summary": summary, "saved": saved }))?;
            } else {
                println!("{}", summary.summary);
                println!(
                    "covered {} of {} memories in {} batch(es); {} omitted, {} truncated",
                    summary.included_ids.len(),
                    summary.included_ids.len() + summary.omitted_ids.len(),
                    summary.batches,
                    summary.omitted_ids.len(),
                    summary.truncated_ids.len()
                );
                if let Some(saved) = saved {
                    println!("saved as {} ({})", saved.id, saved.kind);
                }
            }
        }
        AiCommand::SummarizeText {
            content,
            content_file,
            max_chars,
        } => {
            let text = read_content(content, content_file)?;
            let summary = khemnora_core::summarize_text(provider.as_ref(), &text, max_chars, None)?;
            if json {
                print_json(&serde_json::json!({ "summary": summary }))?;
            } else {
                println!("{summary}");
            }
        }
        AiCommand::Capability { task } => {
            use khemnora_core::model_capability::{
                evaluate_model, ModelTask, RuntimeCompatibility,
            };
            let wanted = match task.as_deref() {
                Some(name) => Some(
                    *ModelTask::ALL
                        .iter()
                        .find(|candidate| candidate.as_str() == name)
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "unknown task `{name}`; use one of: {}",
                                ModelTask::ALL
                                    .iter()
                                    .map(|task| task.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        })?,
                ),
                None => None,
            };
            let mut report = evaluate_model(
                provider.as_ref(),
                provider.model(),
                RuntimeCompatibility::supported("provider resolved"),
                &khemnora_core::generation::CancelToken::new(),
            );
            if let Some(wanted) = wanted {
                report.tasks.retain(|entry| entry.task == wanted);
                report.outcomes.retain(|entry| entry.task == wanted);
                // The structured-output count describes the probes shown.
                let probes = report
                    .outcomes
                    .iter()
                    .filter(|outcome| outcome.structured)
                    .count();
                let passed = report
                    .outcomes
                    .iter()
                    .filter(|outcome| outcome.structured && outcome.passed)
                    .count();
                report.structured_output =
                    khemnora_core::model_capability::StructuredOutput { probes, passed };
            }
            if json {
                print_json(&report)?;
            } else {
                println!("model: {}", report.model);
                let runtime = match report.runtime.compatible {
                    Some(true) => "compatible",
                    Some(false) => "unsupported",
                    None => "unknown",
                };
                println!("runtime: {runtime} ({})", report.runtime.detail);
                for entry in &report.tasks {
                    println!(
                        "{:<22} {:<19} {}/{} probes",
                        entry.task.as_str(),
                        entry.level.as_str(),
                        entry.passed,
                        entry.probes
                    );
                }
                println!(
                    "structured output: {}/{} JSON probes passed",
                    report.structured_output.passed, report.structured_output.probes
                );
                if report.structured_output.passed < report.structured_output.probes {
                    println!(
                        "note: a model can run inference and still fail structured \
                         instruction-following; check the per-task levels above"
                    );
                }
                if !report.outcomes.is_empty() {
                    println!();
                }
                for outcome in &report.outcomes {
                    println!(
                        "{:<20} {:<4} {}",
                        outcome.id,
                        if outcome.passed { "pass" } else { "fail" },
                        outcome.detail
                    );
                }
                println!();
                println!("Fixed probe evidence only; not a general quality guarantee.");
            }
        }
        AiCommand::Provider => {
            unreachable!("provider status is handled before provider resolution")
        }
    }
    Ok(())
}

fn run_knowledge(
    store: &mut Store,
    command: KnowledgeCommand,
    actor: &str,
    config: &Config,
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
        KnowledgeCommand::Quality(cmd) => run_knowledge_quality(store, cmd, actor, config, json),
        KnowledgeCommand::Related { id, limit, offset } => {
            let report = store.related_knowledge_page(&id, limit, offset)?;
            if json {
                print_json(&report)?;
            } else if report.rows.is_empty() {
                println!("no related memories for {id}");
            } else {
                for row in &report.rows {
                    println!(
                        "{} [{} {} {:.2}]",
                        row.memory_id,
                        row.kind,
                        row.relation.as_str(),
                        row.confidence
                    );
                    println!("    {}", row.excerpt);
                    for line in &row.evidence {
                        println!("    - {line}");
                    }
                }
                println!(
                    "classified {} candidate(s) from {} memories{}",
                    report.classified,
                    report.scanned,
                    if report.bounded {
                        " (bounded: the vault is larger than this scan)"
                    } else {
                        ""
                    }
                );
                if report.bounded {
                    println!(
                        "scanned {} of {} active memories ({} omitted, limit {}); \
                         results may be incomplete",
                        report.scanned, report.available, report.omitted, report.scan_limit
                    );
                }
                if let Some(next) = report.next_offset {
                    println!("next page: --offset {next} (snapshot {})", report.snapshot);
                }
            }
            Ok(())
        }
        KnowledgeCommand::Connection {
            from,
            to,
            depth,
            nodes,
        } => {
            let connection = store.memory_connection(&from, &to, depth, nodes)?;
            if json {
                print_json(&connection)?;
            } else {
                if connection.found {
                    println!("path found ({} step(s)):", connection.path.len());
                    for (index, step) in connection.path.iter().enumerate() {
                        println!("  {}. {} {}: {}", index + 1, step.node, step.id, step.label);
                        if let Some(via) = &step.via {
                            println!("     via {}: {}", via.edge, via.detail);
                        }
                    }
                } else {
                    println!("no path found between {from} and {to}");
                }
                if !connection.shared_entities.is_empty() {
                    println!("shared entities: {}", connection.shared_entities.join(", "));
                }
                println!(
                    "visited {} node(s); depth limit {}; node limit {}{}",
                    connection.visited_nodes,
                    connection.depth_limit,
                    connection.node_limit,
                    if connection.bounded {
                        "; search was bounded"
                    } else {
                        ""
                    }
                );
                for note in &connection.notes {
                    println!("note: {note}");
                }
            }
            Ok(())
        }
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

fn run_knowledge_quality(
    store: &mut Store,
    command: KnowledgeQualityCommand,
    actor: &str,
    config: &Config,
    json: bool,
) -> Result<()> {
    use khemnora_core::quality_review::{QualityDecisionStatus, QualityScanOptions};

    match command {
        KnowledgeQualityCommand::Scan {
            near_threshold,
            limit,
            include_decided,
        } => {
            let report = store.scan_quality_issues(&QualityScanOptions {
                near_duplicate_threshold: near_threshold,
                limit,
                include_decided,
                ..Default::default()
            })?;
            if json {
                print_json(&report)?;
            } else {
                println!("open issues: {}", report.open_count());
                for (kind, count) in &report.by_kind {
                    println!("  {kind:<16} {count}");
                }
                for issue in &report.issues {
                    println!(
                        "{} [{} {} {}] {}",
                        issue.id,
                        issue.kind.as_str(),
                        issue.certainty.as_str(),
                        issue.assessment.as_str(),
                        issue.title
                    );
                    println!("    {}", issue.explanation);
                    if !issue.memory_ids.is_empty() {
                        println!("    memories: {}", issue.memory_ids.join(", "));
                    }
                    if let Some(decision) = &issue.decision {
                        println!(
                            "    decided: {} by {}",
                            decision.status.as_str(),
                            decision.actor
                        );
                    }
                }
                if report.bounded {
                    println!("bounded: raise --limit to see more");
                }
            }
        }
        KnowledgeQualityCommand::Decisions => {
            let decisions = store.quality_decisions()?;
            if json {
                print_json(&decisions)?;
            } else if decisions.is_empty() {
                println!("no quality decisions");
            } else {
                for decision in decisions {
                    println!(
                        "{} [{}] {}  {}",
                        decision.issue_id,
                        decision.kind,
                        decision.status.as_str(),
                        decision.note.unwrap_or_default()
                    );
                }
            }
        }
        KnowledgeQualityCommand::Dismiss {
            issue,
            note,
            near_threshold,
        } => {
            record_quality_decision(
                store,
                &issue,
                QualityDecisionStatus::Dismissed,
                note.as_deref(),
                near_threshold,
                actor,
                json,
            )?;
        }
        KnowledgeQualityCommand::Resolve {
            issue,
            note,
            near_threshold,
        } => {
            record_quality_decision(
                store,
                &issue,
                QualityDecisionStatus::Resolved,
                note.as_deref(),
                near_threshold,
                actor,
                json,
            )?;
        }
        KnowledgeQualityCommand::Reopen { issue } => {
            let removed = store.clear_quality_decision(&issue, actor)?;
            if json {
                print_json(&serde_json::json!({ "issue": issue, "reopened": removed }))?;
            } else if removed {
                println!("reopened {issue}");
            } else {
                println!("no decision stored for {issue}");
            }
        }
        KnowledgeQualityCommand::Compare {
            issue,
            near_threshold,
        } => {
            let (_, left, right) = store.quality_pair_memories(&issue, near_threshold)?;
            let provider = provider_for_vault(config)?;
            let assessment =
                khemnora_core::memory_ai::compare_memory_pair(provider.as_ref(), &left, &right)
                    .map_err(|error| {
                        anyhow::anyhow!(
                            "{error}\nhint: {}",
                            khemnora_core::memory_ai::next_step(&error)
                        )
                    })?;
            if json {
                print_json(&assessment)?;
            } else {
                println!(
                    "{} vs {}: {} (confidence {:.2})",
                    assessment.left_id,
                    assessment.right_id,
                    assessment.relation.as_str(),
                    assessment.confidence
                );
                for line in &assessment.evidence {
                    println!("  {line}");
                }
                for quote in &assessment.quotes {
                    println!(
                        "  quote [{}] {}",
                        quote.memory_id.chars().take(8).collect::<String>(),
                        quote.text
                    );
                }
                println!("model: {} - advisory only", assessment.model);
            }
        }
        KnowledgeQualityCommand::Supersede {
            issue,
            by,
            superseded,
            note,
            near_threshold,
        } => {
            let current = store.quality_issue(&issue, near_threshold)?;
            let superseded_id = match superseded {
                Some(id) => id,
                None if current.memory_ids.len() == 2 => current
                    .memory_ids
                    .iter()
                    .find(|id| **id != by)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("--by must be one of the issue's memories"))?,
                None => bail!(
                    "issue {issue} references {} memories; pass --superseded",
                    current.memory_ids.len()
                ),
            };
            let decision = store.record_supersession(
                &current.id,
                current.kind,
                &current.memory_ids,
                &superseded_id,
                &by,
                note.as_deref(),
                actor,
            )?;
            if json {
                print_json(&decision)?;
            } else {
                println!(
                    "{} {} (superseded {} by {})",
                    decision.status.as_str(),
                    decision.issue_id,
                    superseded_id,
                    by
                );
                if let Some(note) = &decision.note {
                    println!("  {note}");
                }
            }
        }
        KnowledgeQualityCommand::Unsupersede {
            issue,
            near_threshold,
        } => {
            let link = store.undo_supersession(&issue, near_threshold, actor)?;
            if json {
                print_json(&link)?;
            } else {
                println!(
                    "removed supersedes link {} -> {}; issue reopened",
                    link.from_memory_id, link.to_memory_id
                );
            }
        }
    }
    Ok(())
}

/// Look the issue up in a fresh scan so the decision stores its current kind
/// and memory ids instead of trusting the caller.
fn record_quality_decision(
    store: &mut Store,
    issue_id: &str,
    status: khemnora_core::quality_review::QualityDecisionStatus,
    note: Option<&str>,
    near_threshold: f64,
    actor: &str,
    json: bool,
) -> Result<()> {
    use khemnora_core::quality_review::QualityScanOptions;
    let report = store.scan_quality_issues(&QualityScanOptions {
        near_duplicate_threshold: near_threshold,
        include_decided: true,
        ..Default::default()
    })?;
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.id == issue_id)
        .with_context(|| {
            format!(
                "quality issue `{issue_id}` not found in this vault; \
                 run `khem quality scan --include-decided` to list current ids"
            )
        })?;
    let decision = store.record_quality_decision(
        &issue.id,
        issue.kind,
        &issue.memory_ids,
        status,
        note,
        actor,
    )?;
    if json {
        print_json(&decision)?;
    } else {
        println!(
            "{} {} ({} memories)",
            decision.status.as_str(),
            decision.issue_id,
            decision.memory_ids.len()
        );
    }
    Ok(())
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
        KnowledgeClaimCommand::UndoSupersede { id, note } => {
            let claim = store.undo_claim_supersession(&id, actor, note.as_deref())?;
            print_claim(&claim, json)
        }
        KnowledgeClaimCommand::History { id } => {
            let history = store.claim_history(&id)?;
            if json {
                print_json(&history)
            } else {
                for (index, claim) in history.iter().enumerate() {
                    println!(
                        "{}. {}  [{}]  tx {} .. {}  valid {} .. {}",
                        index + 1,
                        claim.id,
                        claim.status,
                        claim.tx_from,
                        claim.tx_to.clone().unwrap_or_else(|| "open".into()),
                        claim.valid.from.clone().unwrap_or_else(|| "unknown".into()),
                        claim.valid.to.clone().unwrap_or_else(|| "unknown".into()),
                    );
                }
                Ok(())
            }
        }
        KnowledgeClaimCommand::Explain { left, right } => {
            let pair = store.explain_claim_pair(&left, &right)?;
            if json {
                print_json(&pair)
            } else {
                println!("relation:   {}", pair.relation.as_str());
                println!("score:      {:.3}", pair.score);
                println!("valid time: {}", pair.valid_relation.as_str());
                println!(
                    "compatible: unit={} scope={} polarity={} object={}",
                    pair.unit_compatible,
                    pair.scope_compatible,
                    pair.polarity_compatible,
                    pair.object_compatible
                );
                for reason in &pair.reasons {
                    println!("  reason: {reason}");
                }
                Ok(())
            }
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
        KnowledgeEntityCommand::AliasList { entity } => {
            let aliases = store.entity_aliases_detailed(&entity)?;
            if json {
                print_json(&aliases)
            } else if aliases.is_empty() {
                println!("no aliases for {entity}");
                Ok(())
            } else {
                for alias in aliases {
                    println!(
                        "{}  [{}]{}  confidence {:.2}{}",
                        alias.alias,
                        alias.kind,
                        alias
                            .language
                            .as_deref()
                            .map(|language| format!(" ({language})"))
                            .unwrap_or_default(),
                        alias.confidence,
                        alias
                            .source_memory_id
                            .as_deref()
                            .map(|memory| format!("  from memory {memory}"))
                            .unwrap_or_default()
                    );
                }
                Ok(())
            }
        }
        KnowledgeEntityCommand::AliasRemove { entity, alias } => {
            let removed = store.remove_entity_alias(&entity, &alias, actor)?;
            if json {
                print_json(&serde_json::json!({ "removed": removed }))
            } else {
                println!(
                    "alias {alias} -> {entity}: {}",
                    if removed { "removed" } else { "not found" }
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

fn parse_policy_scope(kind: &str, id: &str) -> Result<khemnora_core::PolicyScope> {
    use khemnora_core::{PolicyScope, PolicyScopeKind};

    let kind: PolicyScopeKind = kind.parse()?;
    if kind == PolicyScopeKind::Global && !id.is_empty() {
        bail!("the global policy scope has no id; omit --scope-id");
    }
    if kind != PolicyScopeKind::Global && id.trim().is_empty() {
        bail!("{} policy scope requires --scope-id", kind.as_str());
    }
    Ok(PolicyScope {
        kind,
        id: id.to_string(),
    })
}

fn parse_limit_scope(kind: &str, id: &str) -> Result<khemnora_core::LimitScope> {
    use khemnora_core::{LimitScope, LimitScopeKind};

    let kind: LimitScopeKind = kind.parse()?;
    if kind == LimitScopeKind::Global && !id.is_empty() {
        bail!("the global limit scope has no id; omit --scope-id");
    }
    if kind != LimitScopeKind::Global && id.trim().is_empty() {
        bail!("{} limit scope requires --scope-id", kind.as_str());
    }
    Ok(LimitScope {
        kind,
        id: id.to_string(),
    })
}

fn print_observed(outcome: &khemnora_core::cognitive::ObserveOutcome) {
    println!(
        "autonomy: {} (policy {})",
        outcome.policy.autonomy, outcome.policy.id
    );
    for (index, candidate) in outcome.candidates.iter().enumerate() {
        println!();
        println!(
            "{}. [{} -> {}]  {}",
            index + 1,
            candidate.source,
            candidate.classification.layer,
            truncate(&candidate.content, 70)
        );
        println!(
            "   decision: {}  policy: {} ({})",
            candidate.decision.as_str(),
            candidate.policy.action.as_str(),
            candidate.policy.autonomy
        );
        println!(
            "   attention: {:.3}  importance: {:.3}  confidence: {:.3}",
            candidate.attention.score, candidate.plan.importance, candidate.plan.confidence
        );
        if let Some(id) = &candidate.memory_id {
            println!("   memory:   {id}");
        }
        if let Some(id) = &candidate.proposal_id {
            println!("   proposal: {id}");
        }
        if let Some(id) = &candidate.working_item_id {
            println!("   working:  {id}");
        }
        for reason in &candidate.explanation {
            println!("   - {reason}");
        }
    }
    println!();
    println!(
        "created: {}  existing: {}  proposals: {}  events: {}",
        outcome.created.len(),
        outcome.existing.len(),
        outcome.proposals.len(),
        outcome.events.len()
    );
}

fn run_cognitive(
    store: &mut Store,
    command: CognitiveCommand,
    actor: &str,
    config: &Config,
    json: bool,
) -> Result<()> {
    use khemnora_core::{
        assemble_context_package, builtin_evaluation_dataset, evaluate_retrieval_learning,
        inspect_memory_cognition, observe, process_memory_events, reflect, retrieval_context_key,
        AgentIdentity, AutonomyPolicyInput, CandidateSource, CognitiveProposalStatus,
        CognitiveRetrievalRequest, ContextPackageRequest, EvolutionRequest, LearningSignal,
        MaintenanceKind, MaintenanceStatus, MemoryEventStatus, MemoryLayer, MemoryLimitsInput,
        MemoryOperation, MemoryProposalKind, MemoryScoreWeights, NewMaintenanceTask,
        NewWorkingItem, NewWorkingSession, RetrievalEvaluationDataset, TaskFeedbackInput,
        WorkingItemRole, WorkingSessionStatus,
    };

    match command {
        CognitiveCommand::Status => {
            let overview = store.cognitive_overview()?;
            if json {
                print_json(&overview)?;
            } else {
                println!("memories by layer:");
                for (layer, count) in &overview.memories_by_layer {
                    println!("  {:<11} {count}", layer.as_str());
                }
                println!(
                    "working:    {} sessions, {} items",
                    overview.working_sessions_active, overview.working_items_active
                );
                println!(
                    "proposals:  {} proposed, {} approved",
                    overview.proposals_proposed, overview.proposals_approved
                );
                println!(
                    "events:     {} pending, {} dead",
                    overview.events_pending, overview.events_failed
                );
                println!("reflection: {} runs", overview.reflection_runs);
                println!("usage:      {} memories", overview.memories_with_usage);
                println!(
                    "autonomy:   {} (scope {}:{})",
                    overview.autonomy.autonomy,
                    overview.autonomy.scope.kind.as_str(),
                    overview.autonomy.scope.id
                );
            }
        }
        CognitiveCommand::Working(action) => match action {
            CognitiveWorkingCommand::Create {
                goal,
                project,
                agent,
                ttl_minutes,
            } => {
                let mut new = NewWorkingSession::new(agent);
                if let Some(goal) = goal {
                    new = new.with_goal(goal);
                }
                if let Some(project) = project {
                    new = new.with_project(project);
                }
                if let Some(ttl) = ttl_minutes {
                    new = new.with_ttl_minutes(ttl);
                }
                let session = store.create_working_session(&new)?;
                print_value(&session, json)?;
            }
            CognitiveWorkingCommand::List { status, limit } => {
                let status = status
                    .map(|raw| raw.parse::<WorkingSessionStatus>())
                    .transpose()?;
                let sessions = store.list_working_sessions(status, limit)?;
                print_value(&sessions, json)?;
            }
            CognitiveWorkingCommand::Show { id } => {
                let session = store
                    .get_working_session(&id)?
                    .with_context(|| format!("working session {id} not found"))?;
                let items = store.list_working_items(
                    &id,
                    true,
                    khemnora_core::cognitive::MAX_WORKING_ITEMS,
                )?;
                if json {
                    print_json(&serde_json::json!({
                        "session": session,
                        "items": items,
                    }))?;
                } else {
                    println!("session:  {}  [{}]", session.id, session.status.as_str());
                    println!("agent:    {}", session.agent_id);
                    if let Some(project) = &session.project_id {
                        println!("project:  {project}");
                    }
                    if let Some(goal) = &session.goal {
                        println!("goal:     {goal}");
                    }
                    println!("created:  {}", session.created_at);
                    println!("updated:  {}", session.updated_at);
                    println!("expires:  {}", session.expires_at.as_deref().unwrap_or("-"));
                    println!("items:    {}", items.len());
                    for item in items {
                        println!(
                            "  {}  [{}{}]  {:.2}  {}",
                            item.id,
                            item.role,
                            if item.pinned { ", pinned" } else { "" },
                            item.importance,
                            truncate(&item.content, 60)
                        );
                    }
                }
            }
            CognitiveWorkingCommand::Close { id } => {
                let session = store.close_working_session(&id)?;
                print_value(&session, json)?;
            }
            CognitiveWorkingCommand::Add {
                session,
                role,
                content,
                importance,
                pinned,
                memory,
            } => {
                let role: WorkingItemRole = role.parse()?;
                let mut item = NewWorkingItem::new(role, content)
                    .with_importance(importance)
                    .pinned(pinned);
                if let Some(memory) = memory {
                    item = item.with_memory(memory);
                }
                let item = store.add_working_item(&session, &item)?;
                print_value(&item, json)?;
            }
            CognitiveWorkingCommand::Items {
                session,
                include_expired,
                limit,
            } => {
                let items = store.list_working_items(&session, include_expired, limit)?;
                print_value(&items, json)?;
            }
            CognitiveWorkingCommand::Context { session, budget } => {
                let context =
                    store.assemble_working_context(&session, budget, &HeuristicTokenizer)?;
                if json {
                    print_json(&context)?;
                } else {
                    print!("{}", context.render());
                    println!(
                        "tokens: {}/{}  omitted: {}  expired: {}",
                        context.tokens_used, context.token_budget, context.omitted, context.expired
                    );
                }
            }
            CognitiveWorkingCommand::Prune { session, at } => {
                let at = at.unwrap_or_else(khemnora_core::now_rfc3339);
                let removed = store.prune_working_items(session.as_deref(), &at)?;
                if json {
                    print_json(&serde_json::json!({ "removed": removed, "at": at }))?;
                } else {
                    println!("pruned {removed} expired working item(s) at {at}");
                }
            }
        },
        CognitiveCommand::Observe {
            content,
            agent,
            project,
            session,
            source,
            layer,
            tag,
            entity,
            valid_from,
            valid_to,
            document_title,
            document_content,
        } => {
            let document = match (document_title, document_content) {
                (Some(title), Some(content)) => {
                    Some(store.add_document(&NewDocument::new(title, content), &agent)?)
                }
                (None, None) => None,
                _ => bail!("pass both --document-title and --document-content, or neither"),
            };
            let source: CandidateSource = source.parse()?;
            let mut request = khemnora_core::cognitive::ObserveRequest::new(
                AgentIdentity::with_id(agent.clone(), agent),
                content,
                source,
            );
            if let Some(project) = project {
                request = request.with_project(project);
            }
            if let Some(session) = session {
                request = request.with_session(session);
            }
            if let Some(layer) = layer {
                let layer: MemoryLayer = layer.parse()?;
                request = request.with_layer(layer);
            }
            request = request
                .with_tags(tag)
                .with_entities(entity)
                .with_validity(valid_from, valid_to);
            let outcome = observe(store, &request)?;
            if json {
                match &document {
                    Some(document) => print_json(&serde_json::json!({
                        "document": document,
                        "outcome": outcome,
                    }))?,
                    None => print_json(&outcome)?,
                }
            } else {
                if let Some(document) = &document {
                    println!("document: {}  {}", document.id, document.title);
                    println!();
                }
                print_observed(&outcome);
            }
        }
        CognitiveCommand::Search {
            query,
            session,
            project,
            goal,
            as_of,
            mode,
            limit,
            no_usage,
            remember_in_working,
        } => {
            let loaded = load_embedder(config);
            let embedder = loaded.as_ref();
            store.reindex(embedder)?;
            let mut request = CognitiveRetrievalRequest::for_text(query);
            request.query.mode = SearchMode::parse(&mode)
                .ok_or_else(|| anyhow::anyhow!("unknown search mode `{mode}`"))?;
            request.query.limit = limit;
            request.goal = goal;
            request.project_id = project;
            request.working_session_id = session;
            request.as_of = as_of;
            request.record_usage = !no_usage;
            request.remember_in_working = remember_in_working;
            let result = khemnora_core::cognitive_retrieve(store, &request, embedder)?;
            if json {
                print_json(&result)?;
            } else if result.hits.is_empty() {
                println!("no matches");
            } else {
                for (rank, hit) in result.hits.iter().enumerate() {
                    println!(
                        "{}. score {:.3} (base {:.3})  {}",
                        rank + 1,
                        hit.signals.adjusted_score,
                        hit.signals.base_score,
                        truncate(&hit.hit.memory.content, 70)
                    );
                    println!(
                        "   {}  [{}]  r{}",
                        hit.hit.memory.id, hit.hit.memory.kind, hit.hit.memory.revision
                    );
                    println!(
                        "   signals: relevance {:.2} goal {:.2} working {:.2} semantic {:.2} \
                         temporal {:.2} graph {:.2} entity {:.2} source {:.2} usage {:.2} \
                         contradiction {:.2} freshness {:.2}",
                        hit.signals.relevance,
                        hit.signals.goal,
                        hit.signals.working,
                        hit.signals.semantic,
                        hit.signals.temporal,
                        hit.signals.graph,
                        hit.signals.entity,
                        hit.signals.source_reliability,
                        hit.signals.usage,
                        hit.signals.contradiction,
                        hit.signals.freshness
                    );
                    println!("   why: {}", hit.explanation);
                }
                println!(
                    "candidates: {}  usage recorded: {}{}",
                    result.candidate_count,
                    result.usage_recorded,
                    if result.lexical_fallback {
                        "  (lexical fallback)"
                    } else {
                        ""
                    }
                );
            }
        }
        CognitiveCommand::Consolidate {
            limit,
            propose,
            agent,
        } => {
            if propose {
                let outcomes = store.propose_episodic_consolidation(limit, &agent)?;
                if json {
                    print_json(&outcomes)?;
                } else if outcomes.is_empty() {
                    println!("no episodic candidates to propose");
                } else {
                    for outcome in &outcomes {
                        println!(
                            "proposal {}  score {:.2}  members {}",
                            outcome.proposal.id,
                            outcome.candidate.score,
                            outcome.candidate.member_ids.len()
                        );
                    }
                }
            } else {
                let candidates = store.find_episodic_candidates(limit)?;
                if json {
                    print_json(&candidates)?;
                } else if candidates.is_empty() {
                    println!("no episodic candidates");
                } else {
                    for candidate in &candidates {
                        println!(
                            "score {:.2}  members {}  {}",
                            candidate.score,
                            candidate.member_ids.len(),
                            candidate.reasons.join("; ")
                        );
                        for id in &candidate.member_ids {
                            println!("  {id}");
                        }
                    }
                }
            }
        }
        CognitiveCommand::Reflect {
            scope,
            propose,
            agent,
        } => {
            let report = reflect(store, &scope, propose, &agent)?;
            if json {
                print_json(&report)?;
            } else {
                println!("reflection: {}  [{}]", report.id, report.status);
                println!(
                    "window:     {} .. {}",
                    report.window_start.as_deref().unwrap_or("unknown"),
                    report.window_end.as_deref().unwrap_or("unknown")
                );
                println!("findings:   {}", report.findings.len());
                println!("proposals:  {}", report.proposal_count);
                for finding in &report.findings {
                    println!(
                        "  [{}] {:.2}  {}{}",
                        finding.kind.as_str(),
                        finding.score,
                        finding.summary,
                        finding
                            .proposal_id
                            .as_ref()
                            .map(|id| format!("  -> {id}"))
                            .unwrap_or_default()
                    );
                }
            }
        }
        CognitiveCommand::Proposal(action) => match action {
            CognitiveProposalCommand::List {
                status,
                kind,
                limit,
            } => {
                let status = status
                    .map(|raw| raw.parse::<CognitiveProposalStatus>())
                    .transpose()?;
                let kind = kind
                    .map(|raw| raw.parse::<MemoryProposalKind>())
                    .transpose()?;
                let proposals = store.list_memory_proposals(status, kind, limit)?;
                print_value(&proposals, json)?;
            }
            CognitiveProposalCommand::Show { id } => {
                let proposal = store
                    .get_memory_proposal(&id)?
                    .with_context(|| format!("proposal {id} not found"))?;
                print_value(&proposal, json)?;
            }
            CognitiveProposalCommand::Review {
                id,
                approve,
                reject,
                reviewer,
            } => {
                let approve = match (approve, reject) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => bail!("pass exactly one of --approve or --reject"),
                };
                let proposal = store.review_memory_proposal(&id, approve, &reviewer)?;
                print_value(&proposal, json)?;
            }
            CognitiveProposalCommand::Apply { id } => {
                let proposal = store.apply_memory_proposal(&id, actor)?;
                print_value(&proposal, json)?;
            }
            CognitiveProposalCommand::Revert { id } => {
                let proposal = store.revert_memory_proposal(&id, actor)?;
                print_value(&proposal, json)?;
            }
            CognitiveProposalCommand::History { id } => {
                let history = store.memory_proposal_history(&id)?;
                print_value(&history, json)?;
            }
        },
        CognitiveCommand::Policy(action) => match action {
            CognitivePolicyCommand::List { limit } => {
                let policies = store.list_autonomy_policies(limit)?;
                print_value(&policies, json)?;
            }
            CognitivePolicyCommand::Get {
                scope_kind,
                scope_id,
            } => {
                let scope = parse_policy_scope(&scope_kind, &scope_id)?;
                match store.get_autonomy_policy(&scope)? {
                    Some(policy) => print_value(&policy, json)?,
                    None => {
                        if json {
                            print_json(&serde_json::json!({
                                "scope": scope,
                                "policy": null,
                            }))?;
                        } else {
                            println!("no policy set for {}:{}", scope.kind.as_str(), scope.id);
                            println!(
                                "effective default: {}",
                                khemnora_core::default_cognitive_policy().autonomy
                            );
                        }
                    }
                }
            }
            CognitivePolicyCommand::Set {
                scope_kind,
                scope_id,
                autonomy,
                allow_operation,
                allow_kind,
                require_approval,
                max_importance,
                allow_sensitive,
            } => {
                let scope = parse_policy_scope(&scope_kind, &scope_id)?;
                let operations = allow_operation
                    .iter()
                    .map(|raw| raw.parse::<MemoryOperation>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let kinds = allow_kind
                    .iter()
                    .map(|raw| raw.parse::<MemoryLayer>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let approvals = require_approval
                    .iter()
                    .map(|raw| raw.parse::<MemoryOperation>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let mut input = AutonomyPolicyInput::new(scope, autonomy.parse()?)
                    .allowing(operations)
                    .for_kinds(kinds)
                    .requiring_approval(approvals);
                if let Some(max) = max_importance {
                    if !(0.0..=1.0).contains(&max) {
                        bail!("--max-importance must be between 0 and 1");
                    }
                    input = input.with_max_importance(max);
                }
                input.allow_sensitive = allow_sensitive;
                let policy = store.set_autonomy_policy(&input)?;
                print_value(&policy, json)?;
            }
            CognitivePolicyCommand::Delete {
                scope_kind,
                scope_id,
            } => {
                let scope = parse_policy_scope(&scope_kind, &scope_id)?;
                let deleted = store.delete_autonomy_policy(&scope)?;
                if json {
                    print_json(&serde_json::json!({
                        "scope": scope,
                        "deleted": deleted,
                    }))?;
                } else if deleted {
                    println!("deleted policy for {}:{}", scope.kind.as_str(), scope.id);
                } else {
                    println!("no policy set for {}:{}", scope.kind.as_str(), scope.id);
                }
            }
        },
        CognitiveCommand::Event(action) => match action {
            CognitiveEventCommand::List { status, limit } => {
                let status = status
                    .map(|raw| raw.parse::<MemoryEventStatus>())
                    .transpose()?;
                let events = store.list_memory_events(status, limit)?;
                print_value(&events, json)?;
            }
            CognitiveEventCommand::Process { worker, limit } => {
                let loaded = load_embedder(config);
                let report = process_memory_events(store, &worker, limit, loaded.as_ref())?;
                if json {
                    print_json(&report)?;
                } else {
                    println!(
                        "claimed: {}  completed: {}  failed: {}  dead: {}{}",
                        report.claimed,
                        report.completed,
                        report.failed,
                        report.dead,
                        if report.indexed {
                            "  (index updated)"
                        } else {
                            ""
                        }
                    );
                }
            }
        },
        CognitiveCommand::Score(action) => match action {
            CognitiveScoreCommand::Get => {
                let weights = store.memory_score_weights()?;
                print_value(&weights, json)?;
            }
            CognitiveScoreCommand::Set {
                novelty,
                goal,
                usefulness,
                recurrence,
                user_importance,
                source,
                confidence,
                freshness,
                retrieval,
                relationship,
                contradiction,
                json_weights,
            } => {
                let mut weights = match json_weights {
                    Some(raw) => {
                        let value: serde_json::Value = serde_json::from_str(&raw)
                            .with_context(|| "--json-weights must be a JSON object")?;
                        MemoryScoreWeights::from_json(&value)?
                    }
                    None => store.memory_score_weights()?,
                };
                if let Some(value) = novelty {
                    weights.novelty = value;
                }
                if let Some(value) = goal {
                    weights.goal_relevance = value;
                }
                if let Some(value) = usefulness {
                    weights.long_term_usefulness = value;
                }
                if let Some(value) = recurrence {
                    weights.recurrence = value;
                }
                if let Some(value) = user_importance {
                    weights.user_importance = value;
                }
                if let Some(value) = source {
                    weights.source_reliability = value;
                }
                if let Some(value) = confidence {
                    weights.confidence = value;
                }
                if let Some(value) = freshness {
                    weights.temporal_freshness = value;
                }
                if let Some(value) = retrieval {
                    weights.retrieval_frequency = value;
                }
                if let Some(value) = relationship {
                    weights.relationship_density = value;
                }
                if let Some(value) = contradiction {
                    weights.contradiction_risk = value;
                }
                weights.validate()?;
                store.set_memory_score_weights(&weights, actor)?;
                print_value(&weights, json)?;
            }
        },
        CognitiveCommand::Limits(action) => match action {
            CognitiveLimitsCommand::List { limit } => {
                let limits = store.list_memory_limits(limit)?;
                print_value(&limits, json)?;
            }
            CognitiveLimitsCommand::Get {
                scope_kind,
                scope_id,
            } => {
                let scope = parse_limit_scope(&scope_kind, &scope_id)?;
                match store.get_memory_limits(&scope)? {
                    Some(limits) => print_value(&limits, json)?,
                    None => {
                        if json {
                            print_json(&serde_json::json!({
                                "scope": scope,
                                "limits": null,
                            }))?;
                        } else {
                            println!("no limits set for {}:{}", scope.kind.as_str(), scope.id);
                        }
                    }
                }
            }
            CognitiveLimitsCommand::Set {
                scope_kind,
                scope_id,
                creations_per_hour,
                proposals_per_hour,
                working_sessions,
                reflection_proposals,
                events_per_run,
                max_auto_importance,
                protect_layer,
            } => {
                let scope = parse_limit_scope(&scope_kind, &scope_id)?;
                let mut input = MemoryLimitsInput::new(scope);
                input.max_creations_per_hour = creations_per_hour;
                input.max_proposals_per_hour = proposals_per_hour;
                input.max_open_working_sessions = working_sessions;
                input.max_reflection_proposals = reflection_proposals;
                input.max_events_per_run = events_per_run;
                input.max_auto_importance = max_auto_importance;
                input.protected_kinds = protect_layer
                    .iter()
                    .map(|raw| raw.parse::<MemoryLayer>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let limits = store.set_memory_limits(&input)?;
                print_value(&limits, json)?;
            }
            CognitiveLimitsCommand::Delete {
                scope_kind,
                scope_id,
            } => {
                let scope = parse_limit_scope(&scope_kind, &scope_id)?;
                let deleted = store.delete_memory_limits(&scope)?;
                if json {
                    print_json(&serde_json::json!({
                        "scope": scope,
                        "deleted": deleted,
                    }))?;
                } else if deleted {
                    println!("deleted limits for {}:{}", scope.kind.as_str(), scope.id);
                } else {
                    println!("no limits set for {}:{}", scope.kind.as_str(), scope.id);
                }
            }
        },
        CognitiveCommand::Decision(action) => match action {
            CognitiveDecisionCommand::List { agent, limit } => {
                let decisions = store.list_memory_decisions(agent.as_deref(), limit)?;
                print_value(&decisions, json)?;
            }
        },
        CognitiveCommand::Context {
            task,
            session,
            goal,
            as_of,
            budget,
            max_items,
            layer,
            no_episodes,
            no_procedures,
            render,
        } => {
            let loaded = load_embedder(config);
            let embedder = loaded.as_ref();
            store.reindex(embedder)?;
            let mut request = ContextPackageRequest::new(task);
            if let Some(session) = session {
                request = request.with_session(session);
            }
            if let Some(goal) = goal {
                request = request.with_goal(goal);
            }
            if let Some(as_of) = as_of {
                request = request.as_of(as_of);
            }
            request.token_budget = budget;
            request.max_items = max_items;
            request.layers = layer
                .iter()
                .map(|raw| raw.parse::<MemoryLayer>())
                .collect::<std::result::Result<Vec<_>, _>>()?;
            request.include_episodes = !no_episodes;
            request.include_procedures = !no_procedures;
            let package = assemble_context_package(store, &request, embedder)?;
            if json {
                print_json(&package)?;
            } else if render {
                print!("{}", package.render());
            } else {
                print_value(&package, false)?;
            }
        }
        CognitiveCommand::Inspect { memory_id } => {
            let inspection = inspect_memory_cognition(store, &memory_id)?;
            let decisions: Vec<_> = store
                .list_memory_decisions(None, khemnora_core::cognitive::MAX_COGNITIVE_PAGE)?
                .into_iter()
                .filter(|decision| decision.memory_id.as_deref() == Some(memory_id.as_str()))
                .take(5)
                .collect();
            if json {
                let mut value = serde_json::to_value(&inspection)?;
                if let Some(object) = value.as_object_mut() {
                    object.insert(
                        "recent_decisions".to_string(),
                        serde_json::to_value(&decisions)?,
                    );
                }
                print_json(&value)?;
            } else {
                print_value(&inspection, false)?;
                if !decisions.is_empty() {
                    println!();
                    println!("recent decisions:");
                    for decision in decisions {
                        println!(
                            "  {}  {}  {}",
                            decision.decision.as_str(),
                            decision.agent_id,
                            truncate(&decision.content, 60)
                        );
                    }
                }
            }
        }
        CognitiveCommand::Feedback(action) => match action {
            CognitiveFeedbackCommand::Record {
                task,
                session,
                outcome,
                useful,
                irrelevant,
                missing,
                outdated,
                corrected,
                expanded,
                procedure_ok,
                procedure_failed,
                new_knowledge,
                self_evaluation,
                agent,
                project,
                no_apply,
            } => {
                let mut input = TaskFeedbackInput::new(task);
                input.session_id = session;
                input.task_outcome = outcome.map(|value| value.parse()).transpose()?;
                input.useful_memory_ids = useful;
                input.irrelevant_memory_ids = irrelevant;
                input.missing_information = missing;
                input.outdated_memory_ids = outdated;
                input.corrected_memory_ids = corrected;
                input.expanded_memory_ids = expanded;
                input.successful_procedure_ids = procedure_ok;
                input.failed_procedure_ids = procedure_failed;
                input.new_knowledge = new_knowledge;
                input.self_evaluation = self_evaluation;
                input.agent_id = agent;
                input.project_id = project;
                let outcome = store.record_task_feedback(&input, !no_apply, actor)?;
                print_value(&outcome, json)?;
            }
            CognitiveFeedbackCommand::List { agent, limit } => {
                let feedback = store.list_task_feedback(agent.as_deref(), limit)?;
                print_value(&feedback, json)?;
            }
            CognitiveFeedbackCommand::Show { id } => {
                let feedback = store
                    .list_task_feedback(None, khemnora_core::cognitive::MAX_COGNITIVE_PAGE)?
                    .into_iter()
                    .find(|feedback| feedback.id == id)
                    .with_context(|| format!("feedback {id} not found"))?;
                let adjustments = store.feedback_adjustments(&id)?;
                if json {
                    print_json(&serde_json::json!({
                        "feedback": feedback,
                        "adjustments": adjustments,
                    }))?;
                } else {
                    println!("feedback: {}", feedback.id);
                    println!("task:     {}", feedback.task);
                    println!("agent:    {}", feedback.agent_id.as_deref().unwrap_or("-"));
                    println!("applied:  {}", feedback.applied);
                    println!("created:  {}", feedback.created_at);
                    if let Some(evaluation) = &feedback.self_evaluation {
                        println!("self:     {evaluation}");
                    }
                    println!("adjustments: {}", adjustments.len());
                    for adjustment in adjustments {
                        println!(
                            "  {}  {}  {:?} -> {:?}{}",
                            adjustment.memory_id.as_deref().unwrap_or("-"),
                            adjustment.signal,
                            adjustment.before_utility,
                            adjustment.after_utility,
                            if adjustment.reverted_at.is_some() {
                                "  (reverted)"
                            } else {
                                ""
                            }
                        );
                    }
                }
            }
            CognitiveFeedbackCommand::Revert { id } => {
                let reverted = store.revert_task_feedback(&id, actor)?;
                if json {
                    print_json(&serde_json::json!({
                        "feedback_id": id,
                        "reverted": reverted,
                    }))?;
                } else {
                    println!("reverted {reverted} adjustment(s) for {id}");
                }
            }
            CognitiveFeedbackCommand::Memory {
                memory_id,
                positive,
                negative,
            } => {
                let positive = match (positive, negative) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => bail!("pass exactly one of --positive or --negative"),
                };
                let utility = store.record_memory_feedback(&memory_id, positive, actor)?;
                if json {
                    print_json(&serde_json::json!({
                        "memory_id": memory_id,
                        "positive": positive,
                        "utility": utility,
                    }))?;
                } else {
                    println!(
                        "{} {}: utility {:.3}",
                        memory_id,
                        if positive { "positive" } else { "negative" },
                        utility
                    );
                }
            }
        },
        CognitiveCommand::Maintenance(action) => match action {
            CognitiveMaintenanceCommand::Create {
                kind,
                batch_size,
                max_batches,
                payload,
                agent,
            } => {
                let kind: MaintenanceKind = kind.parse()?;
                let payload = match payload {
                    Some(raw) => serde_json::from_str::<serde_json::Value>(&raw)
                        .with_context(|| "--payload must be valid JSON")?,
                    None => serde_json::json!({}),
                };
                let new = NewMaintenanceTask::new(kind, agent)
                    .with_batch_size(batch_size)
                    .with_max_batches(max_batches)
                    .with_payload(payload);
                let task = store.create_maintenance_task(&new)?;
                print_value(&task, json)?;
            }
            CognitiveMaintenanceCommand::Run { id, worker } => {
                let loaded = load_embedder(config);
                let report = store.run_maintenance_task(&id, &worker, loaded.as_ref())?;
                print_value(&report, json)?;
            }
            CognitiveMaintenanceCommand::List { status, limit } => {
                let status = status
                    .map(|raw| raw.parse::<MaintenanceStatus>())
                    .transpose()?;
                let tasks = store.list_maintenance_tasks(status, limit)?;
                print_value(&tasks, json)?;
            }
            CognitiveMaintenanceCommand::Show { id } => {
                let task = store
                    .get_maintenance_task(&id)?
                    .with_context(|| format!("maintenance task {id} not found"))?;
                print_value(&task, json)?;
            }
            CognitiveMaintenanceCommand::Cancel { id, agent } => {
                let task = store.request_maintenance_cancel(&id, &agent)?;
                print_value(&task, json)?;
            }
        },
        CognitiveCommand::Learning(action) => match action {
            CognitiveLearningCommand::Status { context } => {
                let settings = store.adaptive_retrieval_settings()?;
                let weights = match &context {
                    Some(context) => vec![store.learned_retrieval_weights(context)?],
                    None => store.list_learned_retrieval_weights(20)?,
                };
                let history = store.retrieval_learning_history(context.as_deref(), 5)?;
                print_value(
                    &serde_json::json!({
                        "settings": settings,
                        "context": context,
                        "weights": weights,
                        "recent_history": history,
                    }),
                    json,
                )?;
            }
            CognitiveLearningCommand::Weights { context, limit } => match context {
                Some(context) => {
                    let weights = store.learned_retrieval_weights(&context)?;
                    print_value(&weights, json)?;
                }
                None => {
                    let weights = store.list_learned_retrieval_weights(limit)?;
                    print_value(&weights, json)?;
                }
            },
            CognitiveLearningCommand::History { context, limit } => {
                let history = store.retrieval_learning_history(context.as_deref(), limit)?;
                print_value(&history, json)?;
            }
            CognitiveLearningCommand::Revert { history_id, agent } => {
                let weights = store.revert_retrieval_learning(history_id, &agent)?;
                print_value(&weights, json)?;
            }
            CognitiveLearningCommand::Reset { context, agent } => {
                let reset = store.reset_retrieval_learning(context.as_deref(), &agent)?;
                print_value(
                    &serde_json::json!({ "context": context, "contexts_reset": reset }),
                    json,
                )?;
            }
            CognitiveLearningCommand::Enable { agent } => {
                store.set_adaptive_retrieval_enabled(true, &agent)?;
                print_value(&store.adaptive_retrieval_settings()?, json)?;
            }
            CognitiveLearningCommand::Disable { agent } => {
                store.set_adaptive_retrieval_enabled(false, &agent)?;
                print_value(&store.adaptive_retrieval_settings()?, json)?;
            }
            CognitiveLearningCommand::Label {
                memory_id,
                signal,
                context,
                project,
                task,
                agent,
            } => {
                let signal: LearningSignal = signal.parse()?;
                let context = context
                    .unwrap_or_else(|| retrieval_context_key(project.as_deref(), task.as_deref()));
                let outcome = store.record_learning_label(&memory_id, signal, &context, &agent)?;
                print_value(&outcome, json)?;
            }
            CognitiveLearningCommand::Decay { agent } => {
                let decayed = store.decay_retrieval_learning(&agent)?;
                print_value(&serde_json::json!({ "contexts_decayed": decayed }), json)?;
            }
            CognitiveLearningCommand::Health { context, limit } => {
                let contexts: Vec<String> = match context {
                    Some(context) => vec![context],
                    None => store
                        .list_learned_retrieval_weights(limit)?
                        .into_iter()
                        .map(|weights| weights.context_key)
                        .collect(),
                };
                let health = contexts
                    .iter()
                    .map(|context| store.retrieval_learning_health(context))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                print_value(&health, json)?;
            }
            CognitiveLearningCommand::Guard {
                min_recall_delta,
                min_mrr_delta,
                agent,
            } => {
                let settings = store.adaptive_retrieval_settings()?;
                let loaded = load_embedder(config);
                let report = store.run_learning_guard(
                    loaded.as_ref(),
                    min_recall_delta.unwrap_or(settings.guard_min_recall_delta),
                    min_mrr_delta.unwrap_or(settings.guard_min_mrr_delta),
                    &agent,
                )?;
                print_value(&report, json)?;
            }
            CognitiveLearningCommand::Evaluate { dataset } => {
                let dataset = match dataset {
                    Some(path) => {
                        let raw = std::fs::read_to_string(&path)
                            .with_context(|| format!("read dataset {}", path.display()))?;
                        let value: serde_json::Value = serde_json::from_str(&raw)
                            .with_context(|| format!("parse dataset {}", path.display()))?;
                        RetrievalEvaluationDataset::from_json(&value)?
                    }
                    None => builtin_evaluation_dataset(),
                };
                let loaded = load_embedder(config);
                let comparison = evaluate_retrieval_learning(&dataset, loaded.as_ref())?;
                print_value(&comparison, json)?;
            }
        },
        CognitiveCommand::Utility(action) => match action {
            CognitiveUtilityCommand::Show { memory_id } => {
                let estimate = store
                    .memory_utility_estimate(&memory_id)?
                    .with_context(|| format!("memory {memory_id} not found"))?;
                print_value(&estimate, json)?;
            }
            CognitiveUtilityCommand::List { limit } => {
                let estimates = store.list_memory_utility_estimates(limit)?;
                print_value(&estimates, json)?;
            }
            CognitiveUtilityCommand::History { memory, limit } => {
                let history = store.memory_utility_history(memory.as_deref(), limit)?;
                print_value(&history, json)?;
            }
            CognitiveUtilityCommand::Revert { history_id, agent } => {
                let estimate = store.revert_memory_utility(history_id, &agent)?;
                print_value(&estimate, json)?;
            }
            CognitiveUtilityCommand::Refresh { memory_id, agent } => {
                let estimate =
                    store.refresh_memory_utility(&memory_id, "manual refresh", "cli", &agent)?;
                print_value(&estimate, json)?;
            }
        },
        CognitiveCommand::Evolution(action) => match action {
            CognitiveEvolutionCommand::Run {
                project,
                limit,
                no_proposals,
                agent,
            } => {
                let mut request = EvolutionRequest::new(agent).with_limit(limit);
                if let Some(project) = project {
                    request = request.in_project(project);
                }
                if no_proposals {
                    request = request.without_proposals();
                }
                let run = store.run_memory_evolution(&request)?;
                print_value(&run, json)?;
            }
            CognitiveEvolutionCommand::List { limit } => {
                let runs = store.list_memory_evolution_runs(limit)?;
                print_value(&runs, json)?;
            }
            CognitiveEvolutionCommand::Show { run_id } => {
                let run = store
                    .get_memory_evolution_run(&run_id)?
                    .with_context(|| format!("evolution run {run_id} not found"))?;
                print_value(&run, json)?;
            }
            CognitiveEvolutionCommand::Findings { limit } => {
                let findings = store.recent_evolution_findings(limit)?;
                print_value(&findings, json)?;
            }
        },
        CognitiveCommand::Insights { limit } => {
            let report = store.memory_intelligence(limit)?;
            print_value(&report, json)?;
        }
    }
    Ok(())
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

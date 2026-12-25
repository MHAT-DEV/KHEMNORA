// TypeScript mirror of the KHEMNORA core payloads.
// Rust structs serialize with snake_case field names; command *arguments* are
// camelCase (see api.ts). Keep these in sync with the Rust command contract.

export type MemoryKind =
  | "episodic"
  | "semantic"
  | "procedural"
  | "working"
  | "project"
  | "strategic";

export type VerificationStatus =
  | "unverified"
  | "verified"
  | "user_provided"
  | "ai_generated"
  | "inference"
  | "conflicting"
  | "outdated";

export interface Memory {
  id: string;
  kind: MemoryKind;
  content: string;
  abstraction: string | null;
  cue_anchors: string[];
  confidence: number;
  verification: VerificationStatus;
  importance: number;
  valid_from: string | null;
  valid_to: string | null;
  created_at: string;
  updated_at: string;
  archived_at: string | null;
  revision: number;
  tags: string[];
  metadata: unknown;
}

export interface MemorySource {
  id: number;
  memory_id: string;
  document_id: string | null;
  locator: string | null;
  quote: string | null;
  created_at: string;
}

export interface MemoryRevision {
  memory_id: string;
  revision: number;
  change_kind: string;
  note: string | null;
  snapshot: Memory;
  changed_at: string;
}

export interface MemoryDetail {
  memory: Memory;
  sources: MemorySource[];
  revisions: MemoryRevision[];
}

export interface Document {
  id: string;
  title: string;
  media_type: string;
  origin: string | null;
  content: string;
  content_hash: string;
  created_at: string;
  updated_at: string;
  metadata: unknown;
}

export interface Entity {
  id: string;
  name: string;
  entity_type: string;
  description: string | null;
  aliases: string[];
  created_at: string;
  updated_at: string;
  metadata: unknown;
}

export interface Relationship {
  id: string;
  from_entity_id: string;
  to_entity_id: string;
  relation_type: string;
  confidence: number;
  valid_from: string | null;
  valid_to: string | null;
  source_memory_id: string | null;
  created_at: string;
  updated_at: string;
  metadata: unknown;
}

export interface GraphNeighborhood {
  root: string;
  depth: number;
  entities: Entity[];
  relationships: Relationship[];
}

export interface RetrievalHit {
  memory: Memory;
  score: number;
  channels: string[];
  fts_rank: number | null;
  vector_similarity: number | null;
  graph_score: number | null;
  /** Query entity names or aliases linked to this memory. */
  entity_matches: string[];
  sources: MemorySource[];
}

export interface RetrievalResult {
  hits: RetrievalHit[];
  candidate_count: number;
  expanded_entities: string[];
  adaptive_expanded: boolean;
}

export interface ContextSection {
  label: string;
  memory_id: string | null;
  document_id: string | null;
  content: string;
  tokens: number;
  score: number;
  truncated: boolean;
  channels: string[];
}

export interface AssembledContext {
  task: string;
  profile: "minimal" | "balanced" | "comprehensive";
  token_budget: number;
  tokens_used: number;
  tokenizer: string;
  exact_tokens: boolean;
  sections: ContextSection[];
  memories_considered: number;
  memories_included: number;
  memories_dropped: number;
  sources_included: number;
  duplicates_removed: number;
  progressive_expanded: boolean;
  graph_expanded: boolean;
}

export interface HandoffEvidence {
  memory_id: string;
  kind: MemoryKind;
  content: string;
  score: number;
  source_document_id: string | null;
}

export interface HandoffPackage {
  task: string;
  created_at: string;
  goal: string | null;
  constraints: string[];
  decisions: string[];
  open_questions: string[];
  next_steps: string[];
  evidence: HandoffEvidence[];
  token_budget: number;
  tokens_used: number;
  omitted_items: number;
}

export interface Stats {
  memories_total: number;
  memories_active: number;
  memories_archived: number;
  documents: number;
  tags: number;
  revisions: number;
  audit_entries: number;
}

export interface AuditEntry {
  id: number;
  at: string;
  actor: string;
  action: string;
  entity_type: string;
  entity_id: string | null;
  detail: unknown;
}

export interface IndexReport {
  memories_scanned: number;
  fts_updated: number;
  embeddings_updated: number;
}

export interface StoredEmbeddingModel {
  model: string;
  dimensions: number;
  vectors: number;
  updated_at: string | null;
}

export interface EmbeddingStatus {
  provider: string;
  model: string;
  dimensions: number;
  active_model: string | null;
  model_changed: boolean;
  memories: number;
  embedded: number;
  pending: number;
  dirty: number;
  stored_models: StoredEmbeddingModel[];
}

export interface EmbeddingCapability {
  model: string;
  file: string | null;
  installed: boolean;
  architecture: string | null;
  compatible: boolean | null;
  multilingual: boolean;
  queryPrefix: string;
  documentPrefix: string;
  dimensions: number | null;
  contextLength: number | null;
  detail: string;
  nextStep: string;
}

export interface EmbeddingInfo {
  configuredProvider: string;
  configuredModel: string;
  modelPath: string | null;
  installed: boolean;
  fallback: string | null;
  status: EmbeddingStatus;
  capability?: EmbeddingCapability;
}

export interface VaultInfo {
  vaultDir: string;
  databasePath: string;
  schemaVersion: number;
  encrypted: boolean;
  stats: Stats;
}

/** Opaque cross-process change token; compare `digest` for equality. */
export interface VaultRevision {
  vault: string;
  schemaVersion: number;
  sequence: number;
  digest: string;
}

/** Security state of a vault directory, derived from files on disk. */
export type VaultLifecycleState =
  | "uninitialized"
  | "encrypted"
  | "plaintextLegacy"
  | "interrupted"
  | "needsRecovery";

export interface VaultLifecycleStatus {
  vaultDir: string;
  databasePath: string;
  state: VaultLifecycleState;
  databaseExists: boolean;
  databaseEncrypted: boolean;
  keyEnvelope: boolean;
  pendingEnvelope: boolean;
  auditCheckpoint: boolean;
  configExists: boolean;
  active: boolean;
  detail: string | null;
}

/** Result of creating or converting a vault; the recovery key is shown once. */
export interface VaultCreation {
  info: VaultInfo | null;
  recoveryKey: string | null;
  backup: string | null;
  preserved: string | null;
  warning: string | null;
}

export type VaultCredential = "recovery" | "master";

export interface VaultRecoveryOutcome {
  action: string;
  detail: string | null;
  status: VaultLifecycleStatus;
}

// ------------------------------------------------------------- organization

export type KnowledgeItemKind = "memory" | "document";
export type SavedViewScope = "knowledge" | "graph" | "activity";

export interface Space {
  id: string;
  name: string;
  description: string | null;
  position: number;
  archived_at: string | null;
  created_at: string;
  updated_at: string;
}

export interface Collection {
  id: string;
  space_id: string;
  parent_id: string | null;
  name: string;
  description: string | null;
  position: number;
  archived_at: string | null;
  created_at: string;
  updated_at: string;
  item_count: number;
}

export interface CollectionMember {
  collection_id: string;
  item_kind: KnowledgeItemKind;
  item_id: string;
  is_primary: boolean;
  added_at: string;
}

export interface MembershipView extends CollectionMember {
  collection_name: string;
  space_id: string;
  space_name: string;
}

export interface CollectionItem {
  item_kind: KnowledgeItemKind;
  item_id: string;
  title: string;
  updated_at: string;
  archived: boolean;
  is_primary: boolean;
  added_at: string;
}

export interface CollectionItems {
  items: CollectionItem[];
  total: number;
}

export interface CollectionDeletion {
  collection_id: string;
  collections_removed: number;
  memberships_removed: number;
}

export interface SpaceDeletion {
  space_id: string;
  collections_removed: number;
  memberships_removed: number;
}

export interface TagUsage {
  name: string;
  memories: number;
}

export interface SavedView {
  id: string;
  name: string;
  scope: SavedViewScope;
  config: unknown;
  created_at: string;
  updated_at: string;
}

/** Command args: camelCase, like every other invoke payload. */
export interface SpacePatch {
  name?: string;
  description?: string;
  archived?: boolean;
}

export interface CollectionPatch {
  name?: string;
  description?: string;
  archived?: boolean;
}

export interface CollectionMove {
  spaceId?: string;
  parentId?: string;
  toRoot?: boolean;
  position?: number;
}

export interface AppConfig {
  vaultDir: string;
  aiConfigured: boolean;
  aiModel: string | null;
  embeddingProvider: string;
  embeddingModel: string;
  embeddingInstalled: boolean;
}

export type UpdateChannel = "stable" | "beta";

export interface ReleaseInfo {
  version: string;
  tag: string;
  name: string;
  notes: string;
  publishedAt: string | null;
  prerelease: boolean;
  htmlUrl: string;
  manifestUrl: string | null;
}

export interface UpdateCheck {
  currentVersion: string;
  channel: UpdateChannel;
  available: ReleaseInfo | null;
  latestVersion: string | null;
  /** Epoch seconds of the successful retrieval this came from. */
  checkedAt: number;
  cached: boolean;
  stale: boolean;
  cacheAgeSeconds: number | null;
  source: string;
  warning: string | null;
  diagnostic: string | null;
}

export interface DownloadProgress {
  downloaded: number;
  total: number | null;
}

// ------------------------------------------------------------- notifications

export type NotificationSeverity =
  | "info"
  | "success"
  | "warning"
  | "error"
  | "critical";

export type NotificationCategory =
  | "update"
  | "model"
  | "task"
  | "agent"
  | "vault"
  | "system"
  | "security";

export interface NotificationAction {
  id: string;
  label: string;
  target: string | null;
}

export interface NotificationProgress {
  current: number;
  total: number | null;
  unit: string;
}

export interface NotificationItem {
  id: string;
  category: NotificationCategory;
  eventType: string;
  severity: NotificationSeverity;
  title: string;
  message: string;
  source: string;
  relatedId: string | null;
  target: string | null;
  actions: NotificationAction[];
  dedupKey: string | null;
  progress: NotificationProgress | null;
  metadata: Record<string, string>;
  occurrences: number;
  createdAt: string;
  updatedAt: string;
  readAt: string | null;
  dismissedAt: string | null;
  resolvedAt: string | null;
  expiresAt: string | null;
}

export interface NotificationSummary {
  unread: number;
  importantUnread: number;
  criticalUnread: number;
  active: number;
}

// ------------------------------------------------------------ model discovery

export type ModelFeature = "embedding" | "text_generation" | "reranking";
export type ModelCompatibility =
  | "verified"
  | "potential"
  | "unknown"
  | "unsupported";

export interface ModelFile {
  name: string;
  size: number | null;
  sha256: string | null;
}

export interface HfModelInfo {
  id: string;
  author: string | null;
  description: string | null;
  pipelineTag: string | null;
  tags: string[];
  downloads: number;
  likes: number;
  lastModified: string | null;
  license: string | null;
  gated: boolean;
  private: boolean;
  files: ModelFile[];
}

export interface ModelAssessment {
  model: HfModelInfo;
  compatibility: ModelCompatibility;
  reason: string;
  estimatedMemoryBytes: number | null;
  fitsMemory: boolean | null;
}

export interface GpuInfo {
  name: string;
  vendor: string | null;
  vramBytes: number | null;
}

export interface HardwareProfile {
  os: string;
  arch: string;
  cpu: string | null;
  cpus: number;
  totalMemoryBytes: number | null;
  availableMemoryBytes: number | null;
  gpus: GpuInfo[];
  acceleration: string;
  gpuUsable: boolean;
}

export interface HfIdentity {
  connected: boolean;
  source: string;
}

export interface ModelRecommendation {
  feature: ModelFeature;
  models: ModelAssessment[];
  hardware: HardwareProfile;
  installed: string[];
  explanation: string;
  identity: HfIdentity;
}

export type IntegrityStatus = "verified_sha256" | "size_only" | "unavailable";

export type ModelDownloadOutcome =
  | {
      status: "completed";
      path: string;
      bytes: number;
      sha256: string;
      integrity: IntegrityStatus;
      resumedFrom: number;
    }
  | { status: "paused"; downloaded: number }
  | { status: "cancelled" }
  | { status: "interrupted"; downloaded: number; total: number | null };

export interface ModelProgress {
  downloaded: number;
  total: number | null;
}

// --------------------------------------------------------- local generation

export interface GenerationConfig {
  model: string | null;
  model_path: string | null;
  max_tokens: number;
  context_length: number;
  temperature: number;
  top_k: number;
  top_p: number;
  repeat_penalty: number;
  repeat_last_n: number;
  seed: number;
  stop: string[];
  threads: number;
  gpu_layers: number;
  chat_template: boolean;
}

export interface GenerationOutcome {
  text: string;
  finish: "end_of_generation" | "stop_sequence" | "length" | "cancelled";
  prompt_tokens: number;
  prompt_tokens_dropped: number;
  generated_tokens: number;
  context_length: number;
  elapsed_ms: number;
}

export interface RuntimeEvidence {
  modelFile: string;
  fileSize: number;
  fingerprint: string;
  backendVersion: string;
  status: string;
  dimensions: number | null;
  task: string;
  generatedTokens: number | null;
  contextLength: number | null;
  detail: string;
  elapsedMs: number;
  checkedAt: string;
}

export interface GenerationStatus {
  backend: string;
  acceleration: string;
  gpuUsable: boolean;
  backendNote: string | null;
  modelPath: string | null;
  modelInstalled: boolean;
  runtimeStatus: string;
  evidence: RuntimeEvidence | null;
  config: GenerationConfig;
  installedModels: string[];
}

// -------------------------------------------------- local AI memory workflows

export interface MemoryAiStatus {
  available: boolean;
  provider: string;
  model: string;
  modelPath: string | null;
  reason: string | null;
}

export interface AiEntity {
  name: string;
  entityType: string;
}

export interface AiFact {
  statement: string;
  sourceQuote: string | null;
  origin: "source" | "model";
}

export interface DuplicateCandidate {
  memoryId: string;
  content: string;
  overlap: string;
}

export interface MemoryEnrichment {
  memoryId: string;
  originalContent: string;
  improvedContent: string | null;
  summary: string | null;
  suggestedKind: MemoryKind | null;
  suggestedTags: string[];
  entities: AiEntity[];
  keyFacts: AiFact[];
  missingContext: string[];
  possibleDuplicates: DuplicateCandidate[];
  model: string;
}

export interface AiRelationship {
  from: string;
  to: string;
  relation: string;
}

export interface ExtractedMemorySuggestion {
  kind: MemoryKind;
  content: string;
  confidence: number;
  tags: string[];
  cue_anchors: string[];
}

export interface StructuredExtraction {
  summary: string;
  keyFacts: AiFact[];
  entities: AiEntity[];
  concepts: string[];
  relationships: AiRelationship[];
  suggestedTags: string[];
  suggestedMemories: ExtractedMemorySuggestion[];
  model: string;
}

export interface CollectionSummary {
  summary: string;
  includedIds: string[];
  omittedIds: string[];
  truncatedIds: string[];
  batches: number;
  model: string;
}

// ------------------------------------------------------ capability and quality

export type CapabilityLevel =
  | "unsupported"
  | "unknown"
  | "runtime_compatible"
  | "task_compatible"
  | "inference_verified"
  | "quality_evaluated";

export type ModelTask =
  | "text_generation"
  | "instruction_following"
  | "memory_enrichment"
  | "structured_extraction"
  | "summarization"
  | "knowledge_comparison"
  | "embedding"
  | "semantic_retrieval";

export interface RuntimeCompatibility {
  compatible: boolean | null;
  detail: string;
}

export interface ProbeOutcome {
  id: string;
  task: ModelTask;
  language: "english" | "thai" | "mixed";
  completed: boolean;
  passed: boolean;
  placeholderOrEcho: boolean;
  structured: boolean;
  languagePreserved: boolean | null;
  detail: string;
}

export interface TaskCapability {
  task: ModelTask;
  level: CapabilityLevel;
  probes: number;
  passed: number;
  notes: string[];
}

export interface CapabilityReport {
  model: string;
  runtime: RuntimeCompatibility;
  cancelled: boolean;
  probesRun: number;
  outcomes: ProbeOutcome[];
  tasks: TaskCapability[];
  structuredOutput: { probes: number; passed: number };
}

export interface BenchmarkEmbedding {
  model_id: string;
  dimensions: number;
  semantic: boolean;
}

export interface RetrievalBenchmarkMetrics {
  queries: number;
  recall_at_5: number;
  recall_at_10: number;
  mrr: number;
  context_relevance: number;
  precision_at_5: number;
  ndcg_at_10: number;
  duplicate_retrieval_rate: number;
  mean_latency_ms: number;
  misses: Array<{
    text: string;
    relevant_ranks: Record<string, number | null>;
    top_keys: string[];
  }>;
}

export interface RetrievalBenchmarkReport {
  benchmark: string;
  mode: string;
  options: { limit: number; deduplicate: boolean; diversify: boolean };
  embedding: BenchmarkEmbedding | null;
  indexing_latency_ms: number;
  embedding_storage_bytes: number;
  overall: RetrievalBenchmarkMetrics;
  by_language: Record<string, RetrievalBenchmarkMetrics>;
}


export type QualityIssueKind =
  | "duplicate"
  | "near_duplicate"
  | "contradiction"
  | "outdated"
  | "uncertain"
  | "weak_provenance";

export type QualityCertainty = "definite" | "candidate";
export type QualityDecisionStatus = "dismissed" | "resolved";

export type QualityAssessment =
  | "exact_duplicate"
  | "near_duplicate"
  | "explicit_contradiction"
  | "possible_contradiction"
  | "possible_supersession"
  | "complementary"
  | "uncertain"
  | "weak_provenance";

export type PairRelation =
  | "same_fact"
  | "additional_information"
  | "complementary"
  | "conflict"
  | "uncertain";

/** Advisory model comparison of two memories; it changes nothing. */
export interface MemoryPairAssessment {
  leftId: string;
  rightId: string;
  relation: PairRelation;
  confidence: number;
  evidence: string[];
  /** Evidence spans found verbatim in one of the memories. */
  quotes: { memoryId: string; text: string }[];
  model: string;
  /** Provider calls used: 1, or 2 after the corrective retry. */
  attempts?: number;
  /** The reply was repaired or retried, so it is weaker evidence. */
  repaired?: boolean;
}

export type RelatedKnowledgeKind =
  | "same_fact"
  | "overlapping"
  | "complementary"
  | "possible_conflict"
  | "possible_supersession"
  | "shared_topic"
  | "uncertain";

/** One read-only relationship candidate around a memory. */
export interface RelatedKnowledge {
  memoryId: string;
  kind: string;
  relation: RelatedKnowledgeKind;
  certainty: QualityCertainty;
  confidence: number;
  excerpt: string;
  createdAt: string;
  evidence: string[];
  claimIds: string[];
}

/** One page of related knowledge plus what the bounded pass covered. */
export interface RelatedKnowledgeReport {
  rows: RelatedKnowledge[];
  scanned: number;
  bounded: boolean;
  classified: number;
  offset: number;
  digest: TopicDigest;
  /** Maximum memories one bounded pass can inspect. */
  scanLimit: number;
  /** Active memories in the vault when this page was built. */
  available: number;
  /** Active memories the bounded pass did not inspect. */
  omitted: number;
  /** Offset for the next page, when more candidates exist. */
  nextOffset: number | null;
  /** Fingerprint of the full ranked list, for safe paging. */
  snapshot: string;
  /** The vault changed since the snapshot the caller passed. */
  changed: boolean;
}

export type DigestEvidence = "direct" | "inferred" | "uncertain" | "missing";

/** One deterministic digest line with the records behind it. */
export interface DigestStatement {
  text: string;
  sourceIds: string[];
  evidence: DigestEvidence;
}

/** Deterministic overview of one memory group. */
export interface TopicDigest {
  topic: string;
  statements: DigestStatement[];
  sourceIds: string[];
  conflicts: string[];
  gaps: string[];
  bounded: boolean;
}

export type StatementSupport = "direct" | "partial" | "unsupported";

/** One claim split from a summary sentence. */
export interface AttributedClaim {
  text: string;
  support: StatementSupport;
  sourceIds: string[];
  coverage: number;
  matchedTerms: string[];
  unmatchedTerms: string[];
  combined: boolean;
}

/** Short span from one cited record. */
export interface SourceExcerpt {
  sourceId: string;
  excerpt: string;
}

/** One AI summary sentence with the records whose vocabulary it uses. */
export interface AttributedStatement {
  text: string;
  sourceIds: string[];
  support: StatementSupport;
  matchedTerms: string[];
  coverage?: number;
  claims?: AttributedClaim[];
  combinedSources?: boolean;
  conflictingSources?: boolean;
  outdatedSource?: boolean;
  sourceExcerpts?: SourceExcerpt[];
  unmatchedTerms?: string[];
  explanation?: string;
}

export interface QualityDecision {
  issueId: string;
  kind: string;
  memoryIds: string[];
  status: QualityDecisionStatus;
  note: string | null;
  actor: string;
  createdAt: string;
  updatedAt: string;
}

export interface QualityIssue {
  id: string;
  kind: QualityIssueKind;
  certainty: QualityCertainty;
  assessment: QualityAssessment;
  confidence: number;
  memoryIds: string[];
  claimIds: string[];
  title: string;
  explanation: string;
  evidence: string[];
  decision: QualityDecision | null;
}

export interface QualityScanReport {
  issues: QualityIssue[];
  openTotal: number;
  duplicateGroups: number;
  nearPairs: number;
  claimPairs: number;
  provenanceMemories: number;
  bounded: boolean;
  byKind: Record<string, number>;
}

export interface NotificationListArgs {
  unreadOnly?: boolean;
  importantOnly?: boolean;
  category?: NotificationCategory | null;
  severity?: NotificationSeverity | null;
  includeDismissed?: boolean;
  includeResolved?: boolean;
  limit?: number;
  offset?: number;
}

// ------------------------------------------------------------- command args

export interface MemoryListFilter {
  kind?: MemoryKind | null;
  verification?: VerificationStatus | null;
  tag?: string | null;
  includeArchived: boolean;
  limit: number;
  offset: number;
}

export type SearchMode = "hybrid" | "lexical" | "semantic";

export interface SearchArgs {
  text?: string | null;
  kind?: MemoryKind | null;
  verification?: VerificationStatus | null;
  tag?: string | null;
  entityId?: string | null;
  cue?: string | null;
  validAt?: string | null;
  includeArchived: boolean;
  graphExpand: boolean;
  adaptive: boolean;
  includeSources: boolean;
  rerank: boolean;
  limit: number;
  mode?: SearchMode | null;
  minSimilarity?: number | null;
}

export interface TimelineArgs {
  limit: number;
  offset: number;
  includeArchived: boolean;
}

export interface ContextArgs {
  task: string;
  profile?: "minimal" | "balanced" | "comprehensive" | null;
  budget?: number | null;
  maxMemories?: number | null;
  tag?: string | null;
  entityId?: string | null;
  includeSources: boolean;
}

export interface HandoffArgs {
  task: string;
  budget: number;
  maxItems: number;
}

export interface NewMemoryArgs {
  kind: MemoryKind;
  content: string;
  abstraction?: string | null;
  tags: string[];
  cueAnchors: string[];
  confidence: number;
  verification: VerificationStatus;
  importance: number;
  metadata?: unknown;
}

export interface MemoryPatchArgs {
  content?: string | null;
  abstraction?: string | null;
  tags?: string[] | null;
  cueAnchors?: string[] | null;
  confidence?: number | null;
  verification?: VerificationStatus | null;
  importance?: number | null;
  archive: boolean;
  restore: boolean;
  note?: string | null;
  /** Revision the edit started from; the backend rejects stale updates. */
  expectedRevision?: number | null;
}

// ------------------------------------------------------- MCP & integrations

export type McpCapability =
  | "read"
  | "search"
  | "create"
  | "update"
  | "delete"
  | "admin";

export interface McpToolInfo {
  name: string;
  description: string;
  capability: McpCapability | null;
}

export interface McpClientView {
  id: string;
  name: string;
  capabilities: McpCapability[];
  taskScope: string | null;
  createdAt: string;
  tokenIssuedAt: string;
  expiresAt: string | null;
  revokedAt: string | null;
  lastUsedAt: string | null;
  status: "active" | "revoked" | "expired";
  hasAdmin: boolean;
}

export interface IssuedMcpClient {
  client: McpClientView;
  /** Shown once. Never persisted by the backend or the frontend. */
  token: string;
}

export interface McpServiceView {
  running: boolean;
  pid: number | null;
  startedAt: string | null;
  transport: string;
  endpoint: string | null;
  toolCount: number;
  error: string | null;
  logs: string[];
}

export interface McpSettings {
  defaultCapabilities: McpCapability[];
  defaultExpiryDays: number | null;
}

export interface McpSettingsView {
  settings: McpSettings;
  error: string | null;
}

export interface McpStatus {
  serverName: string;
  protocolVersion: string;
  transport: string;
  endpoint: string | null;
  cliAvailable: boolean;
  cliPath: string | null;
  cliVersion: string | null;
  authRequired: boolean;
  tokenEnv: string;
  tokenFileEnv: string;
  tokenEnvPresent: boolean;
  toolCount: number;
  tools: McpToolInfo[];
  toolsWithoutCapability: string[];
  clientTotal: number;
  clientActive: number;
  clientRevoked: number;
  clientExpired: number;
  settings: McpSettings;
  settingsError: string | null;
  service: McpServiceView;
}

export interface GeneratedConfig {
  preset: string;
  transport: string;
  command: string;
  args: string[];
  config: string;
  warning: string;
}

export interface CliCandidate {
  path: string;
  source: string;
  version: string | null;
  versionError: string | null;
}

export interface CliVerification {
  ok: boolean;
  command: string;
  resolvedPath: string | null;
  version: string | null;
  error: string | null;
  checkedAt: string;
}

export interface PathBackup {
  previous: string;
  applied: string;
  createdAt: string;
  managedDir: string;
}

export interface CliStatus {
  found: boolean;
  executable: string | null;
  source: string | null;
  version: string | null;
  versionError: string | null;
  candidates: CliCandidate[];
  managedDir: string;
  managedCli: string | null;
  managedInstalled: boolean;
  managedDirInUserPath: boolean;
  resolvedFromPath: string | null;
  userPathEntries: number;
  duplicatePathEntries: string[];
  userPathError: string | null;
  pathBackup: PathBackup | null;
  verification: CliVerification | null;
}

export type DiagnosticState = "healthy" | "warning" | "failed" | "unavailable";

export interface DiagnosticCheck {
  id: string;
  state: DiagnosticState;
  summary: string;
  detail: string | null;
  action: string | null;
}

export interface AppInfo {
  name: string;
  version: string;
  executable: string;
  installDir: string;
  dataDir: string;
  temporaryInstall: boolean;
}

export interface VaultDiagnostics {
  schema_version: number;
  integrity: string;
  encrypted: boolean;
  memories: number;
  documents: number;
  fts_entries: number;
  embeddings: number;
  audit_entries: number;
  clients: {
    total: number;
    active: number;
    revoked: number;
    expired: number;
    admin: number;
  };
  ann: {
    present: boolean;
    consistent: boolean;
    stale: boolean;
    embeddings: number;
    assigned: number;
    problem: string | null;
  };
  retrieval_ok: boolean;
  retrieval_error: string | null;
  retrieval_ms: number;
  audit: {
    ok: boolean;
    entries: number;
    head_seq: number;
    problem: string | null;
    checkpoint: string;
  };
  backups: { name: string; size_bytes: number }[];
}

export interface SystemDiagnostics {
  generatedAt: string;
  app: AppInfo;
  checks: DiagnosticCheck[];
  vault: VaultDiagnostics | null;
  cli: CliStatus;
  vaultError: string | null;
}

// ---------------------------------------------------------------- cognitive
// Mirrors khemnora_core::cognitive payloads (snake_case fields). Command
// arguments are camelCase and stay in api.ts.

export type CognitiveLayer = "working" | "episodic" | "semantic" | "procedural";
export type WorkingSessionStatus = "active" | "closed" | "expired";
export type AutonomyLevel = "observe" | "assisted" | "autonomous" | "restricted";
export type PolicyScopeKind = "global" | "agent" | "project" | "memory";
export type PolicyAction = "observe_only" | "execute" | "require_approval" | "deny";
export type MemoryOperation =
  | "create_working"
  | "create_memory"
  | "link_memory"
  | "update_metadata"
  | "update_content"
  | "archive_memory"
  | "supersede_memory"
  | "consolidate_memory"
  | "delete_memory";
export type ProposalKind =
  | "encode"
  | "update"
  | "archive"
  | "link"
  | "consolidate"
  | "supersede";
export type ProposalStatus =
  | "proposed"
  | "approved"
  | "rejected"
  | "applied"
  | "reverted"
  | "failed";
export type CandidateSource =
  | "user_assertion"
  | "agent_observation"
  | "tool_result"
  | "retrieved_document"
  | "inference";
export type ObservedDecision =
  | "created"
  | "existing"
  | "proposed"
  | "observed_only"
  | "skipped_low_attention";
export type TemporalState = "archived" | "future" | "active" | "expired";

export interface PolicyScope {
  kind: PolicyScopeKind;
  id: string;
}

export interface AutonomyPolicy {
  id: string;
  scope: PolicyScope;
  autonomy: AutonomyLevel;
  allowed_kinds: CognitiveLayer[];
  allowed_operations: MemoryOperation[];
  require_approval: MemoryOperation[];
  max_auto_importance: number | null;
  allow_sensitive: boolean;
  created_at: string;
  updated_at: string;
}

export interface CognitiveOverview {
  memories_by_layer: Record<CognitiveLayer, number>;
  working_sessions_active: number;
  working_items_active: number;
  proposals_proposed: number;
  proposals_approved: number;
  events_pending: number;
  events_failed: number;
  reflection_runs: number;
  memories_with_usage: number;
  autonomy: AutonomyPolicy;
}

export interface WorkingSession {
  id: string;
  agent_id: string;
  project_id: string | null;
  goal: string | null;
  status: WorkingSessionStatus;
  metadata: unknown;
  created_at: string;
  updated_at: string;
  expires_at: string | null;
}

export interface WorkingItem {
  id: string;
  session_id: string;
  role: string;
  memory_id: string | null;
  content: string;
  content_key: string;
  importance: number;
  pinned: boolean;
  metadata: unknown;
  created_at: string;
  updated_at: string;
  expires_at: string | null;
}

export interface WorkingContextItem {
  role: string;
  content: string;
  memory_id: string | null;
  importance: number;
  pinned: boolean;
  tokens: number;
  score: number;
  truncated: boolean;
}

export interface WorkingContext {
  session: WorkingSession;
  items: WorkingContextItem[];
  token_budget: number;
  tokens_used: number;
  tokenizer: string;
  exact_tokens: boolean;
  omitted: number;
  expired: number;
}

export interface MemoryProposal {
  id: string;
  kind: ProposalKind;
  target_memory_id: string | null;
  payload: unknown;
  rationale: string;
  confidence: number | null;
  status: ProposalStatus;
  requested_by: string;
  idempotency_key: string | null;
  last_error: string | null;
  created_at: string;
  reviewed_at: string | null;
  reviewed_by: string | null;
  applied_at: string | null;
  reverted_at: string | null;
}

export interface MemoryProposalHistoryEntry {
  id: number;
  proposal_id: string;
  action: string;
  before: unknown;
  after: unknown;
  actor: string;
  created_at: string;
}

export interface MemoryLink {
  from_memory_id: string;
  to_memory_id: string;
  link_type: string;
  created_at: string;
}

/** One node on an explained path between two memories. */
export interface ConnectionVia {
  edge: "memory_entity" | "entity_relationship" | "memory_link";
  relationshipId?: string;
  relationType?: string;
  sourceMemoryId?: string;
  confidence?: number;
  direction?: "forward" | "reverse";
  detail: string;
}

export interface ConnectionStep {
  node: "memory" | "entity";
  id: string;
  label: string;
  via?: ConnectionVia;
}

/** Bounded, explainable connection between two memories. */
export interface MemoryConnection {
  found: boolean;
  from_memory_id: string;
  to_memory_id: string;
  path: ConnectionStep[];
  shared_entities: string[];
  visited_nodes: number;
  bounded: boolean;
  depth_limit?: number;
  node_limit?: number;
  notes?: string[];
}

/** One entity with the number of active memories it connects. */
export interface EntityCluster {
  entity: Entity;
  memory_count: number;
}

// --------------------------------------------------------- claims & merges

export type ClaimStatus = "asserted" | "superseded" | "retracted" | "rejected";

/** One stored subject-predicate-object assertion, serialized by core. */
export interface Claim {
  id: string;
  memory_id: string | null;
  subject_entity_id: string | null;
  subject_text: string;
  predicate: string;
  object_text: string;
  object_entity_id: string | null;
  object_number: number | null;
  object_unit: string | null;
  polarity: number;
  scope: unknown;
  valid: { from: string | null; to: string | null };
  tx_from: string;
  tx_to: string | null;
  confidence: number | null;
  confidence_basis: unknown;
  status: ClaimStatus;
  superseded_by: string | null;
  content_key: string;
  created_at: string;
  updated_at: string;
  metadata: unknown;
}

export interface ClaimEvidence {
  id: number;
  claim_id: string;
  memory_source_id: number | null;
  document_id: string | null;
  locator: string | null;
  quote: string | null;
  source_reliability: number | null;
  reliability_basis: string;
  created_at: string;
}

export interface ClaimConfidence {
  value: number | null;
  reasons: string[];
  unknowns: string[];
}

export type KnowledgeRelationKind =
  | "duplicate"
  | "normalized_duplicate"
  | "near_duplicate"
  | "contradicts"
  | "supersedes"
  | "temporally_distinct"
  | "related"
  | "uncertain";

export type TemporalRelation =
  | "before"
  | "after"
  | "overlaps"
  | "contains"
  | "contained_by"
  | "equal"
  | "uncertain";

/** One claim pair classified by the shared integrity classifier. */
export interface ClaimRelationCandidate {
  left: Claim;
  right: Claim;
  relation: KnowledgeRelationKind;
  score: number;
  reasons: string[];
  valid_relation: TemporalRelation;
  scope_compatible: boolean;
  unit_compatible: boolean;
  polarity_compatible: boolean;
  object_compatible: boolean;
}

export interface EntityAliasRecord {
  alias: string;
  normalized: string;
  kind: string;
  language: string | null;
  confidence: number;
  source_memory_id: string | null;
  created_at: string | null;
}

export type EntityMatchKind = "exact_name" | "exact_alias" | "token_overlap";

export interface EntityCandidate {
  entity: Entity;
  score: number;
  match_kind: EntityMatchKind;
  reasons: string[];
}

export type ConsolidationKind = "memory_merge" | "entity_merge" | "claim_supersede";
export type ConsolidationProposalStatus =
  | "proposed"
  | "approved"
  | "rejected"
  | "applied"
  | "reverted"
  | "failed";

export interface ConsolidationPreview {
  kind: ConsolidationKind;
  target_id: string;
  member_ids: string[];
  effects: string[];
  preserved: string[];
  conflicts: string[];
  reversible: boolean;
}

export interface ConsolidationProposal {
  id: string;
  kind: ConsolidationKind;
  target_kind: string;
  target_id: string;
  member_ids: string[];
  rationale: string | null;
  preview: ConsolidationPreview;
  status: ConsolidationProposalStatus;
  requested_by: string;
  created_at: string;
  reviewed_at: string | null;
  reviewed_by: string | null;
  applied_at: string | null;
  reverted_at: string | null;
}

export interface EntityMergeRecord {
  history_id: string;
  proposal_id: string | null;
  source_id: string;
  target_id: string;
  applied_at: string;
  reverted_at: string | null;
  actor: string;
  note: string | null;
}

export interface EntityMergeOutcome {
  proposal: ConsolidationProposal;
  history_id: string;
  source_id: string;
  target_id: string;
  aliases_moved: number;
  memory_links_moved: number;
  relationships_moved: number;
  relationships_deduplicated: number;
  claims_repointed: number;
}

export interface CognitiveClaim {
  id: string;
  memory_id: string | null;
  subject_text: string;
  predicate: string;
  object_text: string;
  polarity: number;
  confidence: number | null;
  status: string;
  valid: { from: string | null; to: string | null };
  created_at: string;
  updated_at: string;
}

export interface CognitiveInspection {
  memory: Memory;
  layer: CognitiveLayer;
  temporal_state: TemporalState;
  usage: Record<string, unknown> | null;
  entities: Entity[];
  links: MemoryLink[];
  sources: MemorySource[];
  claims: CognitiveClaim[];
  revision_count: number;
  working_references: number;
  proposals: MemoryProposal[];
}

export interface CognitiveClassification {
  layer: CognitiveLayer;
  confidence: number;
  scores: Record<string, number>;
  reasons: string[];
  alternatives: CognitiveLayer[];
}

export interface AttentionScore {
  score: number;
  novelty: number;
  goal_relevance: number;
  source_trust: number;
  salience: number;
  recurrence: number;
  reasons: string[];
}

export interface PolicyDecision {
  action: PolicyAction;
  operation: MemoryOperation;
  autonomy: AutonomyLevel;
  policy_id: string;
  reasons: string[];
}

export interface ObservedCandidate {
  content: string;
  source: CandidateSource;
  classification: CognitiveClassification;
  attention: AttentionScore;
  decision: ObservedDecision;
  policy: PolicyDecision;
  memory_id: string | null;
  proposal_id: string | null;
  working_item_id: string | null;
  event_ids: number[];
  explanation: string[];
}

export interface ObserveOutcome {
  candidates: ObservedCandidate[];
  created: string[];
  existing: string[];
  proposals: string[];
  events: number[];
  document_id: string | null;
  policy: AutonomyPolicy;
}

export type ReflectionFindingKind =
  | "recurring_pattern"
  | "unresolved_question"
  | "knowledge_gap"
  | "procedure_review"
  | "consolidation_candidate"
  | "duplicate_concept"
  | "contradiction"
  | "stale_knowledge"
  | "organization_suggestion";

export interface ReflectionFinding {
  kind: ReflectionFindingKind;
  summary: string;
  evidence_ids: string[];
  score: number;
  proposal_id: string | null;
  proposal_kind: string | null;
}

export interface ReflectionReport {
  id: string;
  scope: string;
  window_start: string | null;
  window_end: string | null;
  status: string;
  findings: ReflectionFinding[];
  proposal_count: number;
  created_at: string;
  completed_at: string | null;
}

export interface AutonomyPolicySetArgs {
  scopeKind: PolicyScopeKind;
  scopeId: string;
  autonomy: AutonomyLevel;
  allowOperations: MemoryOperation[];
  allowKinds: CognitiveLayer[];
  requireApproval: MemoryOperation[];
  maxImportance: number | null;
  allowSensitive: boolean;
}

// ------------------------------------------------- realtime memory engine
// Mirrors khemnora_core::cognitive decision, score, limits, feedback,
// maintenance and context-package payloads (snake_case fields).

export type MemoryDecisionKind =
  | "remember"
  | "enrich"
  | "associate"
  | "conflict"
  | "ignore";

export type LifecycleRecommendation =
  | "retain"
  | "elevate"
  | "consolidate"
  | "archive"
  | "propose_deletion";

export interface SignalContribution {
  name: string;
  value: number;
  weight: number;
  contribution: number;
  reason: string;
}

export interface MemoryScoreSignals {
  novelty: number;
  goal_relevance: number;
  long_term_usefulness: number;
  recurrence: number;
  user_importance: number;
  source_reliability: number;
  confidence: number;
  temporal_freshness: number;
  retrieval_frequency: number;
  relationship_density: number;
  contradiction_risk: number;
}

export interface MemoryScoreWeights extends MemoryScoreSignals {}

export interface MemoryScoreBreakdown {
  score: number;
  signals: MemoryScoreSignals;
  weights: MemoryScoreWeights;
  contributions: SignalContribution[];
  reasons: string[];
}

export interface MemoryDecision {
  agent_id: string;
  project_id: string | null;
  session_id: string | null;
  content: string;
  decision: MemoryDecisionKind;
  layer: CognitiveLayer | null;
  memory_id: string | null;
  duplicate_of: string | null;
  proposal_id: string | null;
  conflict_ids: string[];
  association_ids: string[];
  score: MemoryScoreBreakdown | null;
  policy: PolicyDecision | null;
  importance_delta: number | null;
  lifecycle: LifecycleRecommendation | null;
  rationale: string;
}

export interface RetrievalSignals {
  relevance: number;
  goal: number;
  working: number;
  semantic: number;
  project: number;
  temporal: number;
  graph: number;
  entity: number;
  source_reliability: number;
  usage: number;
  contradiction: number;
  freshness: number;
  base_score: number;
  adjusted_score: number;
}

export interface ContextPackageItem {
  memory_id: string;
  layer: CognitiveLayer;
  content: string;
  tokens: number;
  full_tokens: number;
  truncated: boolean;
  score: number;
  signals: RetrievalSignals;
  provenance: string[];
  explanation: string;
}

export interface OmittedContextItem {
  memory_id: string;
  layer: CognitiveLayer;
  score: number;
  reason: string;
}

export interface ContextExpansionRequest {
  can_expand: boolean;
  remaining_budget: number;
  omitted_count: number;
  suggested_queries: string[];
}

export interface ContextPackage {
  task: string;
  goal: string | null;
  session_id: string | null;
  token_budget: number;
  tokens_used: number;
  tokenizer: string;
  exact_tokens: boolean;
  working: WorkingContext | null;
  items: ContextPackageItem[];
  omitted: OmittedContextItem[];
  expansion: ContextExpansionRequest;
  lexical_fallback: boolean;
}

export type LimitScopeKind = "global" | "agent" | "project";

export interface LimitScope {
  kind: LimitScopeKind;
  id: string;
}

export interface MemoryLimits {
  id: string;
  scope: LimitScope;
  max_creations_per_hour: number | null;
  max_proposals_per_hour: number | null;
  max_open_working_sessions: number | null;
  max_reflection_proposals: number | null;
  max_events_per_run: number | null;
  max_auto_importance: number | null;
  protected_kinds: CognitiveLayer[];
  created_at: string;
  updated_at: string;
}

export interface TaskFeedback {
  id: string;
  task: string;
  agent_id: string | null;
  project_id: string | null;
  useful_memory_ids: string[];
  irrelevant_memory_ids: string[];
  missing_information: string[];
  outdated_memory_ids: string[];
  successful_procedure_ids: string[];
  failed_procedure_ids: string[];
  new_knowledge: string[];
  self_evaluation: string | null;
  applied: boolean;
  learning_applied: boolean;
  learning_context_key: string | null;
  created_at: string;
}

export interface FeedbackAdjustment {
  id: number;
  feedback_id: string;
  memory_id: string | null;
  signal: string;
  before_utility: number | null;
  after_utility: number | null;
  applied_at: string;
  reverted_at: string | null;
}

export interface FeedbackOutcome {
  feedback: TaskFeedback;
  adjustments: FeedbackAdjustment[];
  learning: unknown[];
}

export type LearningSignal =
  | "useful"
  | "irrelevant"
  | "outdated"
  | "procedure_success"
  | "procedure_failure"
  | "corrected"
  | "expanded"
  | "task_success"
  | "task_failure"
  | "caution";

export interface AdaptiveRetrievalSettings {
  enabled: boolean;
  learning_rate: number;
  max_multiplier_delta: number;
  min_positive: number;
  min_negative: number;
  decay_per_day: number;
  max_contexts: number;
}

export interface LearnedRetrievalWeights {
  context_key: string;
  multipliers: Record<string, number>;
  samples: number;
  positive_samples: number;
  negative_samples: number;
  updates: number;
  enabled: boolean;
  updated_at: string;
}

export interface RetrievalLearningHistoryEntry {
  id: number;
  context_key: string;
  before: unknown;
  after: unknown;
  sample_count: number;
  reason: string;
  actor: string;
  created_at: string;
  reverted_at: string | null;
}

export interface ContextUtility {
  value: number;
  positive: number;
  negative: number;
  caution: number;
  updated_at: string;
}

export interface MemoryUtilityEstimate {
  memory_id: string;
  long_term: number;
  context_utility: Record<string, ContextUtility>;
  confidence: number;
  temporal_decay: number;
  redundancy_penalty: number;
  source_reliability: number;
  explanation: string[];
  updated_at: string;
}

export interface MemoryUtilityHistoryEntry {
  id: number;
  memory_id: string | null;
  before_utility: number | null;
  after_utility: number | null;
  before: unknown;
  after: unknown;
  reason: string;
  source: string;
  created_at: string;
  reverted_at: string | null;
}

export interface UsefulMemory {
  memory_id: string;
  content: string;
  effective_utility: number;
  long_term: number;
  confidence: number;
  retrieval_count: number;
  explanation: string[];
}

export interface KnowledgeGapInsight {
  text: string;
  occurrences: number;
}

export interface MemorySignalInsight {
  memory_id: string;
  content: string;
  reason: string;
}

export interface LearningProgress {
  enabled: boolean;
  contexts: number;
  samples: number;
  positive_samples: number;
  negative_samples: number;
  updates: number;
  last_updated: string | null;
}

export interface MemoryIntelligenceReport {
  generated_at: string;
  adaptive: AdaptiveRetrievalSettings;
  progress: LearningProgress;
  most_useful: UsefulMemory[];
  underused_valuable: UsefulMemory[];
  frequently_retrieved_together: Record<string, unknown>[];
  knowledge_gaps: KnowledgeGapInsight[];
  outdated_or_conflicting: MemorySignalInsight[];
  evolution_proposals: MemoryProposal[];
  recent_improvements: Record<string, unknown>[];
}

export interface EvolutionFinding {
  kind: string;
  memory_ids: string[];
  entity_ids: string[];
  detail: string;
  score: number;
  proposal_id: string | null;
}

export interface MemoryEvolutionRun {
  id: string;
  scope: string;
  status: "running" | "completed" | "failed";
  findings: EvolutionFinding[];
  proposal_count: number;
  last_error: string | null;
  created_at: string;
  completed_at: string | null;
}

export type ComponentState =
  | "ready"
  | "fallback"
  | "missing"
  | "not_configured"
  | "error";

export interface ComponentStatus {
  id: string;
  name: string;
  required: boolean;
  status: ComponentState;
  detail: string;
  action: string | null;
}

export interface ComponentReport {
  generated_at: string;
  vault: string;
  schema_version: number;
  latest_schema_version: number;
  cached: boolean;
  fingerprint: string;
  overall: "ready" | "degraded" | "blocked";
  required_missing: string[];
  components: ComponentStatus[];
}

export interface MigrationStatus {
  current_version: number;
  latest_version: number;
  pending: { version: number; name: string }[];
  database_is_newer: boolean;
  history_gap: boolean;
}

export type MaintenanceKind =
  | "embedding"
  | "graph_associations"
  | "duplicate_scan"
  | "episode_consolidation"
  | "stale_knowledge"
  | "contradiction_scan"
  | "importance_recalculation"
  | "archive_recommendations"
  | "retrieval_learning"
  | "utility_recalculation"
  | "memory_evolution"
  | "working_memory_prune";

export type MaintenanceStatus =
  | "pending"
  | "running"
  | "completed"
  | "failed"
  | "cancelled";

export interface MaintenanceTask {
  id: string;
  kind: MaintenanceKind;
  status: MaintenanceStatus;
  cursor: string | null;
  processed: number;
  total: number | null;
  batch_size: number;
  max_batches: number | null;
  attempts: number;
  last_error: string | null;
  payload: unknown;
  result: unknown;
  created_by: string;
  created_at: string;
  updated_at: string;
  started_at: string | null;
  finished_at: string | null;
  cancel_requested_at: string | null;
}

export interface MaintenanceRunReport {
  task_id: string;
  kind: MaintenanceKind;
  status: MaintenanceStatus;
  batches: number;
  processed: number;
  cancelled: boolean;
  result: unknown;
}

export interface ContextPackageArgs {
  task: string;
  sessionId: string | null;
  goal: string | null;
  asOf: string | null;
  tokenBudget: number;
  maxItems: number;
  layers: CognitiveLayer[];
  includeEpisodes: boolean;
  includeProcedures: boolean;
}

export interface LimitSetArgs {
  scopeKind: LimitScopeKind;
  scopeId: string;
  maxCreationsPerHour: number | null;
  maxProposalsPerHour: number | null;
  maxOpenWorkingSessions: number | null;
  maxReflectionProposals: number | null;
  maxEventsPerRun: number | null;
  maxAutoImportance: number | null;
  protectedKinds: CognitiveLayer[];
}

export interface FeedbackRecordArgs {
  task: string;
  agentId: string | null;
  projectId: string | null;
  sessionId: string | null;
  taskOutcome: "success" | "partial" | "failure" | null;
  usefulMemoryIds: string[];
  irrelevantMemoryIds: string[];
  missingInformation: string[];
  outdatedMemoryIds: string[];
  correctedMemoryIds: string[];
  expandedMemoryIds: string[];
  successfulProcedureIds: string[];
  failedProcedureIds: string[];
  newKnowledge: string[];
  selfEvaluation: string | null;
  apply: boolean;
}

// ---------------------------------------------------------- knowledge engine
export type KnowledgeCategory = "code" | "design" | "docs" | "config" | "other";
export type KnowledgeSearchMode = "hybrid" | "lexical" | "semantic";

export interface KnowledgeProvenance {
  source_id: string;
  source_name: string;
  origin: string;
  revision: string;
  generation: number;
  path: string;
  content_hash: string;
  license: string | null;
  index_revision: string;
  trust: string;
}

export interface KnowledgeSymbol {
  name: string;
  kind: string;
  signature: string;
  line: number;
  exported: boolean;
  end_line?: number;
  start_column?: number;
  end_column?: number;
  parent?: string | null;
  parser?: string;
  extraction?: string;
}

export interface KnowledgeCodeReference {
  name: string;
  kind: string;
  line: number;
  column: number;
}

export interface KnowledgeCodeImport {
  module: string;
  kind: string;
  line: number;
}

export interface KnowledgeDesignToken {
  kind: string;
  name: string;
  value: string;
  line: number;
}

export interface KnowledgeHit {
  provenance: KnowledgeProvenance;
  language: string;
  category: KnowledgeCategory;
  title: string;
  snippet: string;
  line_start: number;
  line_end: number;
  score: number;
  fused_score: number;
  bm25_rank: number | null;
  vector_similarity: number | null;
  exact_symbol: string | null;
  channels: string[];
  symbols: KnowledgeSymbol[];
  design_tokens: KnowledgeDesignToken[];
  read_only: boolean;
  untrusted_content: boolean;
}

export interface KnowledgeSearchResult {
  hits: KnowledgeHit[];
  candidate_count: number;
  sources_searched: number;
  cache_hit: boolean;
  cache_key: string;
  index_revision: string;
  read_only: boolean;
}

export interface KnowledgeDocumentView {
  provenance: KnowledgeProvenance;
  language: string;
  category: KnowledgeCategory;
  title: string;
  content: string;
  line_count: number;
  symbols: KnowledgeSymbol[];
  references?: KnowledgeCodeReference[];
  imports?: KnowledgeCodeImport[];
  design_tokens: KnowledgeDesignToken[];
  read_only: boolean;
  untrusted_content: boolean;
}

export interface KnowledgeSnapshotSummary {
  generation: number;
  revision: string;
  db_sha256: string;
  schema_version: number;
  extraction_schema_version: number;
  document_count: number;
  symbol_count: number;
  chunk_count: number;
  design_token_count: number;
  size_bytes: number;
  created_at: string;
  extraction_strategy?: string;
  embedding_provider?: string;
  embedding_model?: string;
  embedding_dimensions?: number;
  embedding_learned?: boolean;
}

export interface KnowledgePackMetadata {
  pack_id: string;
  name: string;
  description: string;
  category: string;
  pack_type: string;
  supported_languages: string[];
  supported_formats: string[];
  extraction_schema_version: number;
  content_fingerprint: string;
  license: string | null;
  provenance: KnowledgeProvenance;
}

export interface KnowledgeSourceManifest {
  schema_version: number;
  source_id: string;
  name: string;
  origin: string;
  kind: "git_remote" | "local_git";
  tracking_ref: string | null;
  pinned_revision: string | null;
  enabled: boolean;
  created_at: string;
  updated_at: string;
  last_checked_at: string | null;
  last_error: string | null;
  license: string | null;
  next_generation: number;
  active_generation: number | null;
  previous_generation: number | null;
  snapshots: KnowledgeSnapshotSummary[];
  last_stats: {
    files_scanned: number;
    indexed_files: number;
    skipped_files: number;
    incremental: boolean;
    ast_files?: number;
    lexical_fallback_files?: number;
    parser_failures?: number;
    syntax_error_files?: number;
    reference_count?: number;
    import_count?: number;
    extraction_strategy?: string;
  } | null;
  skipped: { path: string; reason: string }[];
  pack: KnowledgePackMetadata;
}

export interface KnowledgeOperation {
  source: KnowledgeSourceManifest;
  changed: boolean;
}

export interface KnowledgeSourceStatus {
  source: KnowledgeSourceManifest;
  revision: string | null;
  generation: number | null;
  snapshot_present: boolean;
  integrity_ok: boolean;
  read_only: boolean;
  snapshot_count: number;
  can_rollback: boolean;
  detail: string;
}

export interface KnowledgeEmbeddingProviderStatus {
  provider: string;
  configured_provider: string;
  model_id: string;
  model_version: string;
  dimensions: number;
  tokenizer: string;
  learned: boolean;
  status: string;
  fallback_reason: string | null;
  configured_model_path: string | null;
  max_input_chars: number;
  max_batch: number;
  max_concurrent_requests: number;
  query_prefix: string;
  document_prefix: string;
}

export interface KnowledgeCacheStatus {
  entries: number;
  limit: number;
  hits: number;
  misses: number;
  evictions: number;
  shared: boolean;
  scopes: number;
}

export interface KnowledgeEngineStatus {
  root: string;
  read_only_engine: boolean;
  read_only_enforced: boolean;
  schema_version: number;
  extraction_schema_version: number;
  source_count: number;
  enabled_sources: number;
  snapshot_count: number;
  document_count: number;
  symbol_count: number;
  chunk_count: number;
  design_token_count: number;
  cache_entries: number;
  active_snapshots: string[];
  extraction_strategy?: string;
  parser_registry_version?: string;
  supported_parsers?: string[];
  embedding_provider?: KnowledgeEmbeddingProviderStatus | null;
  cache?: KnowledgeCacheStatus;
}

export interface KnowledgeVerification {
  source_id: string;
  ok: boolean;
  generation: number | null;
  expected_sha256: string | null;
  actual_sha256: string | null;
  schema_version: number | null;
  revision: string | null;
  expected_revision: string | null;
  message: string;
}

export interface KnowledgePackView {
  source_id: string;
  installed: boolean;
  enabled: boolean;
  integrity_ok: boolean;
  active_revision: string | null;
  generation: number | null;
  pack: KnowledgePackMetadata;
}

export interface KnowledgeSourceRequest {
  origin: string;
  name?: string | null;
  reference?: string | null;
  pack?: { name?: string | null; description?: string | null; category?: string | null } | null;
}

export interface KnowledgeSearchQuery {
  text?: string | null;
  exact_symbol?: string | null;
  category?: KnowledgeCategory | null;
  language?: string | null;
  source_id?: string | null;
  mode?: KnowledgeSearchMode;
  limit?: number;
  include_disabled?: boolean;
}

export interface LocalModelFile {
  path: string;
  name: string;
  directory: string;
  sizeBytes: number;
  format: string;
  compatible: boolean;
  reason: string | null;
  fingerprint: string;
  duplicate: boolean;
  duplicateOf: string | null;
  inManagedDir: boolean;
  selectedEmbedding: boolean;
  selectedGeneration: boolean;
}

export interface LocalModelScan {
  directory: string;
  managedDirectory: string;
  entries: LocalModelFile[];
  unsupportedCount: number;
  truncated: boolean;
}

export interface ModelImportProgress {
  name: string;
  copiedBytes: number;
  totalBytes: number;
}

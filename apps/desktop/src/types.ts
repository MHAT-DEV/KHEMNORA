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

export interface EmbeddingInfo {
  configuredProvider: string;
  configuredModel: string;
  modelPath: string | null;
  installed: boolean;
  fallback: string | null;
  status: EmbeddingStatus;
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
}

export interface DownloadProgress {
  downloaded: number;
  total: number | null;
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

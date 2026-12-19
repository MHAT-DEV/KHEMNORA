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

export interface VaultInfo {
  vaultDir: string;
  databasePath: string;
  schemaVersion: number;
  stats: Stats;
}

export interface AppConfig {
  vaultDir: string;
  aiConfigured: boolean;
  aiModel: string | null;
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
}

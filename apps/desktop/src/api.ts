// Typed bridge to the Tauri backend. Every call maps 1:1 to a
// #[tauri::command] in apps/desktop/src-tauri. Command argument names are
// camelCase; payload structs are documented in types.ts.

import { invoke } from "@tauri-apps/api/core";
import type {
  AppConfig,
  AssembledContext,
  AuditEntry,
  AutonomyPolicy,
  AutonomyPolicySetArgs,
  CandidateSource,
  CognitiveInspection,
  CognitiveLayer,
  CognitiveOverview,
  ContextPackage,
  ContextPackageArgs,
  FeedbackOutcome,
  FeedbackRecordArgs,
  LimitScopeKind,
  LimitSetArgs,
  MaintenanceKind,
  MaintenanceRunReport,
  MaintenanceStatus,
  MaintenanceTask,
  MemoryDecision,
  MemoryLimits,
  MemoryConnection,
  EntityCluster,
  AttributedStatement,
  Claim,
  ClaimConfidence,
  ClaimEvidence,
  ClaimRelationCandidate,
  ClaimStatus,
  ConsolidationPreview,
  ConsolidationProposal,
  ConsolidationProposalStatus,
  EntityAliasRecord,
  EntityCandidate,
  EntityMergeOutcome,
  EntityMergeRecord,
  MemoryScoreWeights,
  TaskFeedback,
  AdaptiveRetrievalSettings,
  EvolutionFinding,
  LearnedRetrievalWeights,
  MemoryEvolutionRun,
  MemoryIntelligenceReport,
  MemoryUtilityHistoryEntry,
  RetrievalLearningHistoryEntry,
  ComponentReport,
  MigrationStatus,
  Collection,
  CollectionDeletion,
  CollectionItems,
  CollectionMember,
  CollectionMove,
  CollectionPatch,
  MembershipView,
  MemoryProposal,
  MemoryProposalHistoryEntry,
  ProposalKind,
  ProposalStatus,
  ObserveOutcome,
  ReflectionReport,
  WorkingContext,
  WorkingItem,
  WorkingSession,
  SavedView,
  SavedViewScope,
  Space,
  SpaceDeletion,
  SpacePatch,
  TagUsage,
  CliStatus,
  CliVerification,
  ContextArgs,
  DiagnosticCheck,
  Document,
  EmbeddingInfo,
  Entity,
  GeneratedConfig,
  GenerationConfig,
  GenerationOutcome,
  GenerationStatus,
  MemoryAiStatus,
  MemoryEnrichment,
  StructuredExtraction,
  CollectionSummary,
  CapabilityReport,
  RetrievalBenchmarkReport,
  QualityScanReport,
  QualityDecision,
  QualityDecisionStatus,
  MemoryPairAssessment,
  MemoryLink,
  RelatedKnowledgeReport,
  GraphNeighborhood,
  HandoffArgs,
  HandoffPackage,
  IndexReport,
  IssuedMcpClient,
  McpCapability,
  McpClientView,
  McpServiceView,
  McpSettings,
  McpSettingsView,
  HfIdentity,
  HfModelInfo,
  McpStatus,
  Memory,
  MemoryDetail,
  ModelDownloadOutcome,
  ModelFeature,
  ModelRecommendation,
  LocalModelFile,
  LocalModelScan,
  NotificationItem,
  NotificationListArgs,
  NotificationSummary,
  MemoryListFilter,
  MemoryPatchArgs,
  NewMemoryArgs,
  Relationship,
  RetrievalResult,
  RuntimeEvidence,
  SearchArgs,
  Stats,
  SystemDiagnostics,
  TimelineArgs,
  UpdateChannel,
  UpdateCheck,
  VaultCreation,
  VaultCredential,
  VaultInfo,
  VaultLifecycleStatus,
  VaultRecoveryOutcome,
  VaultRevision,
  KnowledgeDocumentView,
  KnowledgeEngineStatus,
  KnowledgeHit,
  KnowledgePackView,
  KnowledgeSearchQuery,
  KnowledgeSearchResult,
  KnowledgeSourceManifest,
  KnowledgeSourceRequest,
  KnowledgeSourceStatus,
  KnowledgeOperation,
  KnowledgeVerification,
} from "./types";

export const api = {
  openVault: (vaultPath?: string | null) =>
    invoke<VaultInfo>("open_vault", { vaultPath: vaultPath ?? null }),
  vaultStatus: (vaultPath?: string | null) =>
    invoke<VaultLifecycleStatus>("vault_status", { vaultPath: vaultPath ?? null }),
  vaultCreateEncrypted: (vaultPath?: string | null) =>
    invoke<VaultCreation>("vault_create_encrypted", {
      vaultPath: vaultPath ?? null,
    }),
  vaultCreatePlaintext: (vaultPath: string | null | undefined, confirmed: boolean) =>
    invoke<VaultCreation>("vault_create_plaintext", {
      vaultPath: vaultPath ?? null,
      confirmed,
    }),
  vaultUnlock: (
    vaultPath: string | null | undefined,
    key: string | null,
    credential: VaultCredential,
  ) =>
    invoke<VaultInfo>("vault_unlock", {
      vaultPath: vaultPath ?? null,
      key,
      credential,
    }),
  vaultConvertEncrypted: (
    vaultPath: string | null | undefined,
    confirmed: boolean,
  ) =>
    invoke<VaultCreation>("vault_convert_encrypted", {
      vaultPath: vaultPath ?? null,
      confirmed,
    }),
  vaultRecover: (vaultPath?: string | null) =>
    invoke<VaultRecoveryOutcome>("vault_recover", {
      vaultPath: vaultPath ?? null,
    }),
  vaultInfo: () => invoke<VaultInfo>("vault_info"),
  vaultRevision: () => invoke<VaultRevision>("vault_revision"),
  stats: () => invoke<Stats>("stats"),

  listMemories: (filter: MemoryListFilter) =>
    invoke<Memory[]>("list_memories", { filter }),
  getMemory: (id: string) => invoke<MemoryDetail>("get_memory", { id }),
  search: (args: SearchArgs) => invoke<RetrievalResult>("search", { args }),
  embeddingInfo: () => invoke<EmbeddingInfo>("embedding_info"),
  embeddingConfigure: (path: string) =>
    invoke<IndexReport>("embedding_configure", { path }),
  embeddingRebuild: () => invoke<IndexReport>("embedding_rebuild"),
  generationStatus: () => invoke<GenerationStatus>("generation_status"),
  generationSelectModel: (file: string) =>
    invoke<GenerationStatus>("generation_select_model", { file }),
  generationRun: (prompt: string, config?: GenerationConfig) =>
    invoke<GenerationOutcome>("generation_run", {
      prompt,
      config: config ?? null,
    }),
  generationCancel: () => invoke<void>("generation_cancel"),
  generationVerify: () => invoke<RuntimeEvidence>("generation_verify"),
  memoryAiStatus: () => invoke<MemoryAiStatus>("memory_ai_status"),
  memoryAiEnrich: (memoryId: string) =>
    invoke<MemoryEnrichment>("memory_ai_enrich", { memoryId }),
  memoryAiSummarize: (memoryIds: string[], batchChars?: number) =>
    invoke<CollectionSummary>("memory_ai_summarize", {
      memoryIds,
      batchChars: batchChars ?? null,
    }),
  memoryAiSummarizeText: (text: string) =>
    invoke<string>("memory_ai_summarize_text", { text }),
  memoryAiExtract: (text: string) =>
    invoke<StructuredExtraction>("memory_ai_extract", { text }),
  memoryAiCancel: () => invoke<void>("memory_ai_cancel"),
  memoryAiCapability: () => invoke<CapabilityReport>("memory_ai_capability"),
  retrievalBenchmark: (
    mode?: "hybrid" | "lexical" | "semantic",
    deduplicate?: boolean,
    diversify?: boolean,
  ) =>
    invoke<RetrievalBenchmarkReport>("retrieval_benchmark", {
      mode: mode ?? null,
      deduplicate: deduplicate ?? null,
      diversify: diversify ?? null,
    }),
  qualityScan: (
    nearThreshold?: number,
    limit?: number,
    includeDecided?: boolean,
  ) =>
    invoke<QualityScanReport>("quality_scan", {
      nearThreshold: nearThreshold ?? null,
      limit: limit ?? null,
      includeDecided: includeDecided ?? null,
    }),
  qualityDecisions: () => invoke<QualityDecision[]>("quality_decisions"),
  qualityDecide: (
    issueId: string,
    status: QualityDecisionStatus,
    note?: string,
  ) =>
    invoke<QualityDecision>("quality_decide", {
      issueId,
      status,
      note: note ?? null,
    }),
  qualityReopen: (issueId: string) =>
    invoke<boolean>("quality_reopen", { issueId }),
  qualityUnsupersede: (issueId: string) =>
    invoke<MemoryLink>("quality_unsupersede", { issueId }),
  qualityAiCompare: (issueId: string) =>
    invoke<MemoryPairAssessment>("quality_ai_compare", { issueId }),
  qualityRelatedMemories: (
    memoryId: string,
    limit?: number,
    offset?: number,
    expectedSnapshot?: string,
  ) =>
    invoke<RelatedKnowledgeReport>("quality_related_memories", {
      memoryId,
      limit: limit ?? null,
      offset: offset ?? null,
      expectedSnapshot: expectedSnapshot ?? null,
    }),
  qualitySupersede: (
    issueId: string,
    byMemoryId: string,
    supersededMemoryId?: string,
    note?: string,
  ) =>
    invoke<QualityDecision>("quality_supersede", {
      issueId,
      byMemoryId,
      supersededMemoryId: supersededMemoryId ?? null,
      note: note ?? null,
    }),
  createMemory: (input: NewMemoryArgs) =>
    invoke<Memory>("create_memory", { input }),
  updateMemory: (id: string, patch: MemoryPatchArgs) =>
    invoke<Memory>("update_memory", { id, patch }),
  archiveMemory: (id: string) => invoke<Memory>("archive_memory", { id }),
  deleteMemory: (id: string, confirm = false) =>
    invoke<boolean>("delete_memory", { id, confirm }),

  listDocuments: (limit = 50, offset = 0) =>
    invoke<Document[]>("list_documents", { limit, offset }),
  getDocument: (id: string) => invoke<Document | null>("get_document", { id }),
  addDocument: (title: string, content: string, origin?: string | null) =>
    invoke<Document>("add_document", { title, content, origin: origin ?? null }),

  listEntities: (limit = 50, offset = 0) =>
    invoke<Entity[]>("list_entities", { limit, offset }),
  resolveEntity: (name: string, entityType: string) =>
    invoke<Entity>("resolve_entity", { name, entityType }),
  graph: (entityId: string, depth = 2) =>
    invoke<GraphNeighborhood>("graph", { entityId, depth }),
  relationships: (entityId: string) =>
    invoke<Relationship[]>("relationships", { entityId }),
  graphConnection: (
    fromMemoryId: string,
    toMemoryId: string,
    maxDepth?: number,
    maxNodes?: number,
  ) =>
    invoke<MemoryConnection>("graph_connection", {
      fromMemoryId,
      toMemoryId,
      maxDepth: maxDepth ?? null,
      maxNodes: maxNodes ?? null,
    }),
  entityClusters: (limit?: number) =>
    invoke<EntityCluster[]>("entity_clusters", { limit: limit ?? null }),
  entityMemories: (entityId: string, limit?: number, offset?: number) =>
    invoke<Memory[]>("entity_memories", {
      entityId,
      limit: limit ?? null,
      offset: offset ?? null,
    }),
  isolatedMemories: (limit?: number, offset?: number) =>
    invoke<Memory[]>("isolated_memories", {
      limit: limit ?? null,
      offset: offset ?? null,
    }),

  // Claims: browse, explain and undo one recorded supersession.
  listClaims: (status?: ClaimStatus | null, limit?: number) =>
    invoke<Claim[]>("list_claims", {
      status: status ?? null,
      limit: limit ?? null,
    }),
  claimHistory: (id: string) => invoke<Claim[]>("claim_history", { id }),
  explainClaimPair: (leftId: string, rightId: string) =>
    invoke<ClaimRelationCandidate>("explain_claim_pair", { leftId, rightId }),
  claimEvidence: (claimId: string) =>
    invoke<ClaimEvidence[]>("claim_evidence", { claimId }),
  explainClaimConfidence: (claimId: string) =>
    invoke<ClaimConfidence>("explain_claim_confidence", { claimId }),
  undoClaimSupersession: (id: string, note?: string | null, confirm = false) =>
    invoke<Claim>("undo_claim_supersession", {
      id,
      note: note ?? null,
      confirm,
    }),

  // Entity review: aliases, explained merge candidates and reversible merges.
  entityAliases: (entityId: string) =>
    invoke<EntityAliasRecord[]>("entity_aliases", { entityId }),
  addEntityAlias: (
    entityId: string,
    alias: string,
    kind?: string,
    language?: string | null,
    confidence?: number,
    sourceMemoryId?: string | null,
  ) =>
    invoke<boolean>("add_entity_alias", {
      entityId,
      alias,
      kind: kind ?? null,
      language: language ?? null,
      confidence: confidence ?? null,
      sourceMemoryId: sourceMemoryId ?? null,
    }),
  removeEntityAlias: (entityId: string, alias: string, confirm = false) =>
    invoke<boolean>("remove_entity_alias", { entityId, alias, confirm }),
  resolveEntityCandidates: (
    name: string,
    entityType?: string | null,
    limit?: number,
  ) =>
    invoke<EntityCandidate[]>("resolve_entity_candidates", {
      name,
      entityType: entityType ?? null,
      limit: limit ?? null,
    }),
  previewEntityMerge: (sourceId: string, targetId: string) =>
    invoke<ConsolidationPreview>("preview_entity_merge", {
      sourceId,
      targetId,
    }),
  proposeEntityMerge: (sourceId: string, targetId: string, rationale: string) =>
    invoke<ConsolidationProposal>("propose_entity_merge", {
      sourceId,
      targetId,
      rationale,
    }),
  consolidationProposals: (
    status?: ConsolidationProposalStatus | null,
    limit?: number,
  ) =>
    invoke<ConsolidationProposal[]>("consolidation_proposals", {
      status: status ?? null,
      limit: limit ?? null,
    }),
  reviewEntityMerge: (proposalId: string, approve: boolean) =>
    invoke<ConsolidationProposal>("review_entity_merge", {
      proposalId,
      approve,
    }),
  applyEntityMerge: (proposalId: string, confirm = false) =>
    invoke<EntityMergeOutcome>("apply_entity_merge", { proposalId, confirm }),
  revertEntityMerge: (proposalId: string, confirm = false) =>
    invoke<EntityMergeOutcome>("revert_entity_merge", { proposalId, confirm }),
  entityMergeHistory: (entityId: string) =>
    invoke<EntityMergeRecord[]>("entity_merge_history", { entityId }),
  attributeSummary: (summary: string, memoryIds: string[]) =>
    invoke<AttributedStatement[]>("attribute_summary", {
      summary,
      memoryIds,
    }),
  relationshipDelete: (id: string) =>
    invoke<boolean>("relationship_delete", { id }),

  timeline: (args: TimelineArgs) => invoke<Memory[]>("timeline", { args }),
  listAudit: (limit = 50) => invoke<AuditEntry[]>("list_audit", { limit }),

  assembleContext: (args: ContextArgs) =>
    invoke<AssembledContext>("assemble_context", { args }),
  buildHandoff: (args: HandoffArgs) =>
    invoke<HandoffPackage>("build_handoff", { args }),

  reindex: (rebuild = false) => invoke<IndexReport>("reindex", { rebuild }),

  // Organization: spaces, collections, memberships, tags and saved views.
  spaces: (includeArchived = false) =>
    invoke<Space[]>("spaces", { includeArchived }),
  spaceCreate: (name: string, description?: string | null) =>
    invoke<Space>("space_create", { name, description: description ?? null }),
  spaceUpdate: (id: string, patch: SpacePatch) =>
    invoke<Space>("space_update", { id, patch }),
  spaceDelete: (id: string, confirm: boolean) =>
    invoke<SpaceDeletion>("space_delete", { id, confirm }),

  collections: (spaceId?: string | null, includeArchived = false) =>
    invoke<Collection[]>("collections", {
      spaceId: spaceId ?? null,
      includeArchived,
    }),
  collectionCreate: (
    spaceId: string,
    parentId: string | null,
    name: string,
    description?: string | null,
  ) =>
    invoke<Collection>("collection_create", {
      spaceId,
      parentId,
      name,
      description: description ?? null,
    }),
  collectionUpdate: (id: string, patch: CollectionPatch) =>
    invoke<Collection>("collection_update", { id, patch }),
  collectionMove: (id: string, change: CollectionMove) =>
    invoke<Collection>("collection_move", { id, change }),
  collectionDelete: (id: string, confirm: boolean) =>
    invoke<CollectionDeletion>("collection_delete", { id, confirm }),
  collectionMemberAdd: (
    collectionId: string,
    itemKind: string,
    itemId: string,
    primary: boolean,
  ) =>
    invoke<CollectionMember>("collection_member_add", {
      collectionId,
      itemKind,
      itemId,
      primary,
    }),
  collectionMemberRemove: (
    collectionId: string,
    itemKind: string,
    itemId: string,
  ) =>
    invoke<boolean>("collection_member_remove", {
      collectionId,
      itemKind,
      itemId,
    }),
  collectionPrimarySet: (
    itemKind: string,
    itemId: string,
    collectionId?: string | null,
  ) =>
    invoke<void>("collection_primary_set", {
      itemKind,
      itemId,
      collectionId: collectionId ?? null,
    }),
  itemMemberships: (itemKind: string, itemId: string) =>
    invoke<MembershipView[]>("item_memberships", { itemKind, itemId }),
  collectionItems: (collectionId: string, limit = 50, offset = 0) =>
    invoke<CollectionItems>("collection_items", {
      collectionId,
      limit,
      offset,
    }),

  tagsUsage: () => invoke<TagUsage[]>("tags_usage"),
  tagRename: (from: string, to: string) =>
    invoke<TagUsage>("tag_rename", { from, to }),
  tagMerge: (from: string, into: string) =>
    invoke<TagUsage>("tag_merge", { from, into }),
  tagDelete: (name: string) => invoke<boolean>("tag_delete", { name }),

  savedViews: (scope?: SavedViewScope | null) =>
    invoke<SavedView[]>("saved_views", { scope: scope ?? null }),
  savedViewCreate: (name: string, scope: SavedViewScope, config: unknown) =>
    invoke<SavedView>("saved_view_create", { name, scope, config }),
  savedViewUpdate: (id: string, name?: string | null, config?: unknown) =>
    invoke<SavedView>("saved_view_update", {
      id,
      name: name ?? null,
      config: config ?? null,
    }),
  savedViewDelete: (id: string) =>
    invoke<boolean>("saved_view_delete", { id }),

  appConfig: () => invoke<AppConfig>("app_config"),

  cliStatus: () => invoke<CliStatus>("cli_status"),
  cliInstall: (source?: string | null, force = false) =>
    invoke<CliStatus>("cli_install", { source: source ?? null, force }),
  cliAddToPath: () => invoke<CliStatus>("cli_add_to_path"),
  cliRemoveFromPath: () => invoke<CliStatus>("cli_remove_from_path"),
  cliVerify: () => invoke<CliVerification>("cli_verify"),

  mcpStatus: () => invoke<McpStatus>("mcp_status"),
  mcpClients: () => invoke<McpClientView[]>("mcp_clients"),
  mcpClientCreate: (
    name: string,
    capabilities: McpCapability[],
    expiresAt?: string | null,
    taskScope?: string | null,
  ) =>
    invoke<IssuedMcpClient>("mcp_client_create", {
      name,
      capabilities,
      expiresAt: expiresAt ?? null,
      taskScope: taskScope ?? null,
    }),
  mcpClientRotate: (client: string) =>
    invoke<IssuedMcpClient>("mcp_client_rotate", { client }),
  mcpClientRevoke: (client: string) =>
    invoke<McpClientView>("mcp_client_revoke", { client }),
  mcpClientSetCapabilities: (client: string, capabilities: McpCapability[]) =>
    invoke<McpClientView>("mcp_client_set_capabilities", {
      client,
      capabilities,
    }),
  mcpSettingsGet: () => invoke<McpSettingsView>("mcp_settings_get"),
  mcpSettingsSave: (settings: McpSettings) =>
    invoke<McpSettings>("mcp_settings_save", { settings }),
  mcpClientConfig: (preset: string, token: string) =>
    invoke<GeneratedConfig>("mcp_client_config", { preset, token }),
  mcpServiceStart: (token: string) =>
    invoke<McpServiceView>("mcp_service_start", { token }),
  mcpServiceStop: () => invoke<McpServiceView>("mcp_service_stop"),
  mcpServiceStatus: () => invoke<McpServiceView>("mcp_service_status"),
  mcpDiagnostics: () => invoke<DiagnosticCheck[]>("mcp_diagnostics"),
  systemDiagnostics: () =>
    invoke<SystemDiagnostics>("system_diagnostics"),

  // Cognitive memory: working memory, reviewable proposals, autonomy,
  // reflection, observation, feedback and inspection.
  cognitiveOverview: () => invoke<CognitiveOverview>("cognitive_overview"),
  workingSessions: (includeClosed = false) =>
    invoke<WorkingSession[]>("working_sessions", { includeClosed }),
  workingSessionCreate: (
    goal: string,
    projectId?: string | null,
    ttlMinutes?: number | null,
  ) =>
    invoke<WorkingSession>("working_session_create", {
      goal,
      projectId: projectId ?? null,
      ttlMinutes: ttlMinutes ?? null,
    }),
  workingSessionClose: (id: string) =>
    invoke<WorkingSession>("working_session_close", { id }),
  workingItems: (sessionId: string) =>
    invoke<WorkingItem[]>("working_items", { sessionId }),
  workingContext: (sessionId: string, budget: number) =>
    invoke<WorkingContext>("working_context", { sessionId, budget }),
  memoryProposals: (
    status?: ProposalStatus | null,
    kind?: ProposalKind | null,
    limit = 50,
  ) =>
    invoke<MemoryProposal[]>("memory_proposals", {
      status: status ?? null,
      kind: kind ?? null,
      limit,
    }),
  proposalReview: (id: string, approve: boolean) =>
    invoke<MemoryProposal>("proposal_review", { id, approve }),
  proposalApply: (id: string) =>
    invoke<MemoryProposal>("proposal_apply", { id }),
  proposalRevert: (id: string) =>
    invoke<MemoryProposal>("proposal_revert", { id }),
  proposalHistory: (id: string) =>
    invoke<MemoryProposalHistoryEntry[]>("proposal_history", { id }),
  autonomyPolicies: () => invoke<AutonomyPolicy[]>("autonomy_policies"),
  autonomyPolicySet: (args: AutonomyPolicySetArgs) =>
    invoke<AutonomyPolicy>("autonomy_policy_set", {
      scopeKind: args.scopeKind,
      scopeId: args.scopeId,
      autonomy: args.autonomy,
      allowOperations: args.allowOperations,
      allowKinds: args.allowKinds,
      requireApproval: args.requireApproval,
      maxImportance: args.maxImportance,
      allowSensitive: args.allowSensitive,
    }),
  cognitiveReflect: (scope: string, propose: boolean) =>
    invoke<ReflectionReport>("cognitive_reflect", { scope, propose }),
  cognitiveObserve: (
    content: string,
    source: CandidateSource,
    layer?: CognitiveLayer | null,
    sessionId?: string | null,
    projectId?: string | null,
  ) =>
    invoke<ObserveOutcome>("cognitive_observe", {
      content,
      source,
      layer: layer ?? null,
      sessionId: sessionId ?? null,
      projectId: projectId ?? null,
    }),
  memoryFeedback: (id: string, positive: boolean) =>
    invoke<number>("memory_feedback", { id, positive }),
  memoryInspect: (id: string) =>
    invoke<CognitiveInspection>("memory_inspect", { id }),

  // Realtime memory engine: activity, maintenance, context packages,
  // feedback, protection limits and score weights.
  cognitiveDecisions: (agentId?: string | null, limit = 50) =>
    invoke<MemoryDecision[]>("cognitive_decisions", {
      agentId: agentId ?? null,
      limit,
    }),
  cognitiveContextPackage: (args: ContextPackageArgs) =>
    invoke<ContextPackage>("cognitive_context_package", { args }),
  cognitiveScoreWeights: () =>
    invoke<MemoryScoreWeights>("cognitive_score_weights"),
  cognitiveScoreWeightsSet: (weights: MemoryScoreWeights) =>
    invoke<MemoryScoreWeights>("cognitive_score_weights_set", { weights }),
  cognitiveLimits: () => invoke<MemoryLimits[]>("cognitive_limits"),
  cognitiveLimitSet: (input: LimitSetArgs) =>
    invoke<MemoryLimits>("cognitive_limit_set", { input }),
  cognitiveLimitDelete: (scopeKind: LimitScopeKind, scopeId: string) =>
    invoke<boolean>("cognitive_limit_delete", { scopeKind, scopeId }),
  cognitiveFeedbackRecord: (input: FeedbackRecordArgs) =>
    invoke<FeedbackOutcome>("cognitive_feedback_record", { input }),
  cognitiveFeedbackList: (agentId?: string | null, limit = 50) =>
    invoke<TaskFeedback[]>("cognitive_feedback_list", {
      agentId: agentId ?? null,
      limit,
    }),
  cognitiveFeedbackRevert: (id: string) =>
    invoke<number>("cognitive_feedback_revert", { id }),
  cognitiveMaintenanceCreate: (
    kind: MaintenanceKind,
    batchSize: number,
    maxBatches: number,
    payload: unknown,
  ) =>
    invoke<MaintenanceTask>("cognitive_maintenance_create", {
      kind,
      batchSize,
      maxBatches,
      payload,
    }),
  cognitiveMaintenanceRun: (id: string) =>
    invoke<MaintenanceRunReport>("cognitive_maintenance_run", { id }),
  cognitiveMaintenanceList: (status?: MaintenanceStatus | null, limit = 50) =>
    invoke<MaintenanceTask[]>("cognitive_maintenance_list", {
      status: status ?? null,
      limit,
    }),
  cognitiveMaintenanceCancel: (id: string) =>
    invoke<MaintenanceTask>("cognitive_maintenance_cancel", { id }),
  memoryIntelligence: (limit = 20) =>
    invoke<MemoryIntelligenceReport>("memory_intelligence", { limit }),
  retrievalLearningSettings: () =>
    invoke<AdaptiveRetrievalSettings>("retrieval_learning_settings"),
  retrievalLearningSetEnabled: (enabled: boolean) =>
    invoke<AdaptiveRetrievalSettings>("retrieval_learning_set_enabled", {
      enabled,
    }),
  retrievalLearningWeights: (context?: string | null, limit = 20) =>
    invoke<LearnedRetrievalWeights[]>("retrieval_learning_weights", {
      context: context ?? null,
      limit,
    }),
  retrievalLearningHistory: (context?: string | null, limit = 20) =>
    invoke<RetrievalLearningHistoryEntry[]>("retrieval_learning_history", {
      context: context ?? null,
      limit,
    }),
  retrievalLearningRevert: (historyId: number) =>
    invoke<LearnedRetrievalWeights>("retrieval_learning_revert", {
      historyId,
    }),
  retrievalLearningReset: (context?: string | null) =>
    invoke<number>("retrieval_learning_reset", { context: context ?? null }),
  memoryUtilityHistory: (memoryId?: string | null, limit = 20) =>
    invoke<MemoryUtilityHistoryEntry[]>("memory_utility_history", {
      memoryId: memoryId ?? null,
      limit,
    }),
  memoryEvolutionRun: (
    projectId: string | null,
    limit = 200,
    createProposals = true,
  ) =>
    invoke<MemoryEvolutionRun>("memory_evolution_run", {
      projectId,
      limit,
      createProposals,
    }),
  memoryEvolutionList: (limit = 20) =>
    invoke<MemoryEvolutionRun[]>("memory_evolution_list", { limit }),
  memoryEvolutionFindings: (limit = 50) =>
    invoke<EvolutionFinding[]>("memory_evolution_findings", { limit }),
  runtimeComponents: (refresh = false) =>
    invoke<ComponentReport>("runtime_components", { refresh }),
  migrationStatus: () => invoke<MigrationStatus>("migration_status"),

  appVersion: () => invoke<string>("app_version"),
  setWindowTheme: (theme: "light" | "dark") =>
    invoke<void>("set_window_theme", { theme }),
  checkUpdate: (channel: UpdateChannel) =>
    invoke<UpdateCheck>("check_update", { channel }),
  installUpdate: (manifestUrl: string, version: string) =>
    invoke<void>("install_update", { manifestUrl, version }),
  restartApp: () => invoke<void>("restart_app"),
  openReleasesPage: () => invoke<void>("open_releases_page"),

  notificationsList: (args: NotificationListArgs) =>
    invoke<NotificationItem[]>("notifications_list", { args }),
  notificationsSummary: () =>
    invoke<NotificationSummary>("notifications_summary"),
  notificationsMarkRead: (id: string, read: boolean) =>
    invoke<NotificationItem>("notifications_mark_read", { id, read }),
  notificationsMarkAllRead: () =>
    invoke<number>("notifications_mark_all_read"),
  notificationsDismiss: (id: string) =>
    invoke<NotificationItem>("notifications_dismiss", { id }),
  notificationsRestore: (id: string) =>
    invoke<NotificationItem>("notifications_restore", { id }),
  notificationsResolve: (id: string, resolved: boolean) =>
    invoke<NotificationItem>("notifications_resolve", { id, resolved }),
  notificationsClear: (olderThanDays: number) =>
    invoke<number>("notifications_clear", { olderThanDays }),
  notificationsExpire: () => invoke<number>("notifications_expire"),

  modelRecommendations: (feature: ModelFeature) =>
    invoke<ModelRecommendation>("model_recommendations", { feature }),
  modelSearch: (query: string, limit = 10) =>
    invoke<HfModelInfo[]>("model_search", { query, limit }),
  modelDetails: (repo: string) =>
    invoke<HfModelInfo>("model_details", { repo }),
  modelIdentityStatus: () => invoke<HfIdentity>("model_identity_status"),
  modelConnectIdentity: (token: string) =>
    invoke<HfIdentity>("model_connect_identity", { token }),
  modelDisconnectIdentity: () =>
    invoke<HfIdentity>("model_disconnect_identity"),
  modelInstalled: () => invoke<string[]>("model_installed"),
  modelDownload: (
    repo: string,
    file: string,
    expectedSha256: string | null,
    confirm: boolean,
  ) =>
    invoke<ModelDownloadOutcome>("model_download", {
      repo,
      file,
      expectedSha256,
      confirm,
    }),
  modelCancelDownload: () => invoke<void>("model_cancel_download"),
  modelPauseDownload: () => invoke<void>("model_pause_download"),
  modelBrowserScan: (directory?: string | null) =>
    invoke<LocalModelScan>("model_browser_scan", {
      directory: directory ?? null,
    }),
  modelBrowserImport: (source: string) =>
    invoke<LocalModelFile>("model_browser_import", { source }),
  modelBrowserPick: (kind: "file" | "directory") =>
    invoke<string | null>("model_browser_pick", { kind }),

  knowledgeStatus: () => invoke<KnowledgeEngineStatus>("knowledge_status"),
  knowledgeSources: (sourceId?: string | null) =>
    invoke<KnowledgeSourceStatus[]>("knowledge_sources", { sourceId: sourceId ?? null }),
  knowledgePacks: () => invoke<KnowledgePackView[]>("knowledge_packs"),
  knowledgeAddSource: (request: KnowledgeSourceRequest) =>
    invoke<KnowledgeSourceManifest>("knowledge_add_source", { request }),
  knowledgeUpdateSource: (sourceId: string) =>
    invoke<KnowledgeOperation>("knowledge_update_source", { sourceId }),
  knowledgePinSource: (sourceId: string, reference: string) =>
    invoke<KnowledgeOperation>("knowledge_pin_source", { sourceId, reference }),
  knowledgeRebuildSource: (sourceId: string) =>
    invoke<KnowledgeOperation>("knowledge_rebuild_source", { sourceId }),
  knowledgeRollbackSource: (sourceId: string) =>
    invoke<KnowledgeOperation>("knowledge_rollback_source", { sourceId }),
  knowledgeSetSourceEnabled: (sourceId: string, enabled: boolean) =>
    invoke<KnowledgeSourceManifest>("knowledge_set_source_enabled", { sourceId, enabled }),
  knowledgeRemoveSource: (sourceId: string) =>
    invoke<KnowledgeSourceManifest>("knowledge_remove_source", { sourceId }),
  knowledgeVerifySource: (sourceId: string) =>
    invoke<KnowledgeVerification>("knowledge_verify_source", { sourceId }),
  knowledgeVerifyAll: () => invoke<KnowledgeVerification[]>("knowledge_verify_all"),
  knowledgeRecover: () =>
    invoke<{ staging_directories_removed: number; orphan_snapshots_removed: number; sources_recovered: string[]; sources_failed: string[] }>("knowledge_recover"),
  knowledgeSearch: (args: KnowledgeSearchQuery) =>
    invoke<KnowledgeSearchResult>("knowledge_search", { args }),
  knowledgeRead: (sourceId: string, path: string) =>
    invoke<KnowledgeDocumentView>("knowledge_read", { sourceId, path }),
  knowledgeSymbols: (symbol: string, sourceId?: string | null, limit = 20) =>
    invoke<KnowledgeHit[]>("knowledge_symbols", { sourceId: sourceId ?? null, symbol, limit }),
};

export type Api = typeof api;

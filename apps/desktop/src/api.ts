// Typed bridge to the Tauri backend. Every call maps 1:1 to a
// #[tauri::command] in apps/desktop/src-tauri. Command argument names are
// camelCase; payload structs are documented in types.ts.

import { invoke } from "@tauri-apps/api/core";
import type {
  AppConfig,
  AssembledContext,
  AuditEntry,
  ContextArgs,
  Document,
  Entity,
  GraphNeighborhood,
  HandoffArgs,
  HandoffPackage,
  IndexReport,
  Memory,
  MemoryDetail,
  MemoryListFilter,
  MemoryPatchArgs,
  NewMemoryArgs,
  Relationship,
  RetrievalResult,
  SearchArgs,
  Stats,
  TimelineArgs,
  UpdateChannel,
  UpdateCheck,
  VaultInfo,
} from "./types";

export const api = {
  openVault: (vaultPath?: string | null) =>
    invoke<VaultInfo>("open_vault", { vaultPath: vaultPath ?? null }),
  vaultInfo: () => invoke<VaultInfo>("vault_info"),
  stats: () => invoke<Stats>("stats"),

  listMemories: (filter: MemoryListFilter) =>
    invoke<Memory[]>("list_memories", { filter }),
  getMemory: (id: string) => invoke<MemoryDetail>("get_memory", { id }),
  search: (args: SearchArgs) => invoke<RetrievalResult>("search", { args }),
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

  timeline: (args: TimelineArgs) => invoke<Memory[]>("timeline", { args }),
  listAudit: (limit = 50) => invoke<AuditEntry[]>("list_audit", { limit }),

  assembleContext: (args: ContextArgs) =>
    invoke<AssembledContext>("assemble_context", { args }),
  buildHandoff: (args: HandoffArgs) =>
    invoke<HandoffPackage>("build_handoff", { args }),

  reindex: (rebuild = false) => invoke<IndexReport>("reindex", { rebuild }),
  appConfig: () => invoke<AppConfig>("app_config"),

  appVersion: () => invoke<string>("app_version"),
  setWindowTheme: (theme: "light" | "dark") =>
    invoke<void>("set_window_theme", { theme }),
  checkUpdate: (channel: UpdateChannel) =>
    invoke<UpdateCheck>("check_update", { channel }),
  installUpdate: (manifestUrl: string, version: string) =>
    invoke<void>("install_update", { manifestUrl, version }),
  restartApp: () => invoke<void>("restart_app"),
};

export type Api = typeof api;

// Write-through wrappers around the Tauri bridge.
//
// Every wrapper awaits the backend call first and only then publishes an
// event: the UI never reports success before the transaction committed.

import { api } from "./api";
import { appEvents } from "./events";
import { pendingWork } from "./window";
import type {
  CollectionMove,
  CollectionPatch,
  Document,
  Entity,
  IndexReport,
  McpCapability,
  Memory,
  MemoryPatchArgs,
  NewMemoryArgs,
  SavedViewScope,
  SpacePatch,
} from "./types";

function changedOrganization(id: string | undefined, action: string) {
  appEvents.emit({
    type: "organization.changed",
    origin: "desktop",
    resource: "organization",
    resourceId: id,
    detail: { action },
  });
}

function changedMemory(memory: Memory, detail?: Record<string, unknown>) {
  appEvents.emit({
    type: "memory.changed",
    origin: "desktop",
    resource: "memory",
    resourceId: memory.id,
    revision: memory.revision,
    detail,
  });
}

/**
 * Track every vault write until it settles. The restart coordinator waits for
 * this registry, so a restart cannot kill a half-committed transaction.
 */
function tracked<T extends Record<string, unknown>>(group: T): T {
  const wrapped: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(group)) {
    wrapped[name] =
      typeof value === "function"
        ? (...args: unknown[]) =>
            pendingWork.run(name, () =>
              (value as (...args: unknown[]) => Promise<unknown>)(...args),
            )
        : value;
  }
  return wrapped as T;
}

export const mutations = tracked({
  async createMemory(input: NewMemoryArgs): Promise<Memory> {
    const memory = await api.createMemory(input);
    changedMemory(memory, { created: true });
    return memory;
  },

  async updateMemory(id: string, patch: MemoryPatchArgs): Promise<Memory> {
    const memory = await api.updateMemory(id, patch);
    changedMemory(memory, { updated: true });
    return memory;
  },

  async archiveMemory(id: string): Promise<Memory> {
    const memory = await api.archiveMemory(id);
    changedMemory(memory, { archived: true });
    return memory;
  },

  async restoreMemory(id: string, note?: string): Promise<Memory> {
    const memory = await api.updateMemory(id, {
      archive: false,
      restore: true,
      note: note ?? null,
    });
    changedMemory(memory, { restored: true });
    return memory;
  },

  async deleteMemory(id: string): Promise<boolean> {
    const deleted = await api.deleteMemory(id, true);
    if (deleted) {
      appEvents.emit({
        type: "memory.deleted",
        origin: "desktop",
        resource: "memory",
        resourceId: id,
      });
    }
    return deleted;
  },

  async relationshipDelete(id: string) {
    const deleted = await api.relationshipDelete(id);
    if (deleted) {
      appEvents.emit({
        type: "entity.changed",
        origin: "desktop",
        resource: "relationship",
        resourceId: id,
        detail: { deleted: true },
      });
    }
    return deleted;
  },

  async addDocument(
    title: string,
    content: string,
    origin?: string | null,
  ): Promise<Document> {
    const document = await api.addDocument(title, content, origin);
    appEvents.emit({
      type: "document.changed",
      origin: "desktop",
      resource: "document",
      resourceId: document.id,
      detail: { created: true },
    });
    return document;
  },

  async resolveEntity(name: string, entityType: string): Promise<Entity> {
    const entity = await api.resolveEntity(name, entityType);
    appEvents.emit({
      type: "entity.changed",
      origin: "desktop",
      resource: "entity",
      resourceId: entity.id,
    });
    return entity;
  },

  /** Reindex with lifecycle events so other views can show progress. */
  async reindex(rebuild = false): Promise<IndexReport> {
    const started = Date.now();
    appEvents.emit({
      type: "index.started",
      origin: "indexer",
      resource: "index",
      detail: { rebuild },
    });
    try {
      const report = await api.reindex(rebuild);
      appEvents.emit({
        type: "index.completed",
        origin: "indexer",
        resource: "index",
        detail: { ...report, rebuild, durationMs: Date.now() - started },
      });
      return report;
    } catch (error) {
      appEvents.emit({
        type: "index.failed",
        origin: "indexer",
        resource: "index",
        detail: { rebuild, error: String(error) },
      });
      throw error;
    }
  },

  async createMcpClient(
    name: string,
    capabilities: McpCapability[],
    expiresAt?: string | null,
    taskScope?: string | null,
  ) {
    const issued = await api.mcpClientCreate(
      name,
      capabilities,
      expiresAt,
      taskScope,
    );
    appEvents.emit({
      type: "mcp.changed",
      origin: "desktop",
      resource: "mcp",
      resourceId: issued.client.id,
      detail: { created: true },
    });
    return issued;
  },

  async rotateMcpClient(id: string) {
    const issued = await api.mcpClientRotate(id);
    appEvents.emit({
      type: "mcp.changed",
      origin: "desktop",
      resource: "mcp",
      resourceId: id,
      detail: { rotated: true },
    });
    return issued;
  },

  async revokeMcpClient(id: string) {
    const client = await api.mcpClientRevoke(id);
    appEvents.emit({
      type: "mcp.changed",
      origin: "desktop",
      resource: "mcp",
      resourceId: id,
      detail: { revoked: true },
    });
    return client;
  },

  // ------------------------------------------------------- organization

  async spaceCreate(name: string, description?: string | null) {
    const space = await api.spaceCreate(name, description);
    changedOrganization(space.id, "space.create");
    return space;
  },

  async spaceUpdate(id: string, patch: SpacePatch) {
    const space = await api.spaceUpdate(id, patch);
    changedOrganization(space.id, "space.update");
    return space;
  },

  async spaceDelete(id: string) {
    const result = await api.spaceDelete(id, true);
    changedOrganization(id, "space.delete");
    return result;
  },

  async collectionCreate(
    spaceId: string,
    parentId: string | null,
    name: string,
    description?: string | null,
  ) {
    const collection = await api.collectionCreate(
      spaceId,
      parentId,
      name,
      description,
    );
    changedOrganization(collection.id, "collection.create");
    return collection;
  },

  async collectionUpdate(id: string, patch: CollectionPatch) {
    const collection = await api.collectionUpdate(id, patch);
    changedOrganization(collection.id, "collection.update");
    return collection;
  },

  async collectionMove(id: string, change: CollectionMove) {
    const collection = await api.collectionMove(id, change);
    changedOrganization(collection.id, "collection.move");
    return collection;
  },

  async collectionDelete(id: string) {
    const result = await api.collectionDelete(id, true);
    changedOrganization(id, "collection.delete");
    return result;
  },

  async collectionMemberAdd(
    collectionId: string,
    itemKind: string,
    itemId: string,
    primary: boolean,
  ) {
    const member = await api.collectionMemberAdd(
      collectionId,
      itemKind,
      itemId,
      primary,
    );
    changedOrganization(itemId, "member.add");
    return member;
  },

  async collectionMemberRemove(
    collectionId: string,
    itemKind: string,
    itemId: string,
  ) {
    const removed = await api.collectionMemberRemove(
      collectionId,
      itemKind,
      itemId,
    );
    changedOrganization(itemId, "member.remove");
    return removed;
  },

  async collectionPrimarySet(
    itemKind: string,
    itemId: string,
    collectionId: string | null,
  ) {
    await api.collectionPrimarySet(itemKind, itemId, collectionId);
    changedOrganization(itemId, "member.primary");
  },

  async tagRename(from: string, to: string) {
    const usage = await api.tagRename(from, to);
    appEvents.emit({
      type: "tag.changed",
      origin: "desktop",
      resource: "tag",
      detail: { action: "rename", from, to },
    });
    return usage;
  },

  async tagMerge(from: string, into: string) {
    const usage = await api.tagMerge(from, into);
    appEvents.emit({
      type: "tag.changed",
      origin: "desktop",
      resource: "tag",
      detail: { action: "merge", from, into },
    });
    return usage;
  },

  async tagDelete(name: string) {
    const deleted = await api.tagDelete(name);
    appEvents.emit({
      type: "tag.changed",
      origin: "desktop",
      resource: "tag",
      detail: { action: "delete", name },
    });
    return deleted;
  },

  async savedViewCreate(name: string, scope: SavedViewScope, config: unknown) {
    const view = await api.savedViewCreate(name, scope, config);
    appEvents.emit({
      type: "savedView.changed",
      origin: "desktop",
      resource: "savedView",
      resourceId: view.id,
      detail: { action: "create", scope },
    });
    return view;
  },

  async savedViewUpdate(id: string, name: string | null, config: unknown) {
    const view = await api.savedViewUpdate(id, name, config);
    appEvents.emit({
      type: "savedView.changed",
      origin: "desktop",
      resource: "savedView",
      resourceId: view.id,
      detail: { action: "update", scope: view.scope },
    });
    return view;
  },

  async savedViewDelete(id: string, scope: SavedViewScope) {
    const deleted = await api.savedViewDelete(id);
    appEvents.emit({
      type: "savedView.changed",
      origin: "desktop",
      resource: "savedView",
      resourceId: id,
      detail: { action: "delete", scope },
    });
    return deleted;
  },

  async setMcpCapabilities(id: string, capabilities: McpCapability[]) {
    const client = await api.mcpClientSetCapabilities(id, capabilities);
    appEvents.emit({
      type: "mcp.changed",
      origin: "desktop",
      resource: "mcp",
      resourceId: id,
      detail: { capabilities },
    });
    return client;
  },
});

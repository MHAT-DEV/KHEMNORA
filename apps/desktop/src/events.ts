// Central application event bus for state synchronization.
//
// Two event classes share one stream:
// - Authoritative events from this webview (a mutation returned its new
//   revision). They carry `revision`, so older duplicates can be dropped.
// - Reconciliation events from the vault watcher (`vault.changed`). They carry
//   an opaque vault `digest`; subscribers reload from the backend instead of
//   applying a payload, so they are always safe to replay.
//
// Events are published only after the backend call resolved, i.e. after the
// SQLite transaction committed. Nothing here predicts a write.

import { useEffect, useRef, useState } from "react";

export type ResourceKind =
  | "vault"
  | "memory"
  | "document"
  | "entity"
  | "relationship"
  | "index"
  | "mcp"
  | "cli"
  | "settings"
  | "organization"
  | "tag"
  | "savedView";

export type AppEventType =
  | "vault.changed"
  | "memory.changed"
  | "memory.deleted"
  | "document.changed"
  | "entity.changed"
  | "index.started"
  | "index.progress"
  | "index.completed"
  | "index.failed"
  | "mcp.changed"
  | "cli.changed"
  | "settings.changed"
  | "organization.changed"
  | "tag.changed"
  | "savedView.changed";

/** Where a change originated. `sync` means the bounded vault watcher. */
export type EventOrigin =
  | "desktop"
  | "cli"
  | "mcp"
  | "indexer"
  | "maintenance"
  | "sync";

export interface AppEvent {
  /** Stable identifier; the same event is applied at most once. */
  id: string;
  type: AppEventType;
  origin: EventOrigin;
  resource: ResourceKind;
  resourceId?: string;
  /** Active vault directory when the event was published. */
  vault?: string;
  /** Entity revision from the backend payload, when one exists. */
  revision?: number;
  /** Audit chain head, when the source knows it (reconciliation events). */
  sequence?: number;
  /** Opaque vault change token (reconciliation events). */
  digest?: string;
  at: string;
  detail?: Record<string, unknown>;
}

export type EmitInput = Omit<AppEvent, "id" | "at" | "vault"> & {
  id?: string;
  at?: string;
};

export interface EventFilter {
  types?: AppEventType[];
  resources?: ResourceKind[];
  resourceId?: string;
}

export type EventListener = (event: AppEvent) => void;

/** Bounded memory: old identifiers are forgotten, never grown forever. */
const MAX_REMEMBERED = 512;

function matches(filter: EventFilter | undefined, event: AppEvent): boolean {
  if (!filter) return true;
  if (filter.types && !filter.types.includes(event.type)) return false;
  if (filter.resources && !filter.resources.includes(event.resource)) return false;
  if (filter.resourceId && event.resourceId !== filter.resourceId) return false;
  return true;
}

export class EventStore {
  private listeners = new Set<EventListener>();
  private seen = new Set<string>();
  private seenOrder: string[] = [];
  private revisions = new Map<string, number>();
  private counter = 0;
  private vault: string | undefined;

  /** Vault identity attached to every event; set by the app shell. */
  setVault(vault: string | undefined) {
    if (this.vault === vault) return;
    this.vault = vault;
    // A different vault invalidates every remembered revision.
    this.revisions.clear();
    this.seen.clear();
    this.seenOrder = [];
  }

  getVault(): string | undefined {
    return this.vault;
  }

  /**
   * Publish an event. Returns the accepted event, or null when it was a
   * duplicate or stale (older revision than one already applied).
   */
  emit(input: EmitInput): AppEvent | null {
    this.counter += 1;
    const event: AppEvent = {
      ...input,
      id:
        input.id ??
        `${input.origin}:${input.type}:${input.resource}:${
          input.resourceId ?? "*"
        }:${input.revision ?? input.digest ?? this.counter}`,
      vault: this.vault,
      at: input.at ?? new Date().toISOString(),
    };

    if (this.seen.has(event.id)) return null;

    if (event.revision !== undefined) {
      const key = `${event.resource}:${event.resourceId ?? "*"}`;
      const last = this.revisions.get(key);
      if (last !== undefined && event.revision <= last) return null;
      this.revisions.set(key, event.revision);
    }

    this.remember(event.id);
    for (const listener of Array.from(this.listeners)) {
      try {
        listener(event);
      } catch (error) {
        // One broken subscriber must not stop delivery to the others.
        console.error("event listener failed", error);
      }
    }
    return event;
  }

  subscribe(listener: EventListener, filter?: EventFilter): () => void {
    const wrapped: EventListener = (event) => {
      if (matches(filter, event)) listener(event);
    };
    this.listeners.add(wrapped);
    return () => {
      this.listeners.delete(wrapped);
    };
  }

  /** Latest known revision for a resource, used by stale-state checks. */
  revisionOf(resource: ResourceKind, resourceId?: string): number | undefined {
    return this.revisions.get(`${resource}:${resourceId ?? "*"}`);
  }

  /** Test hook: drop all state without touching mounted subscribers. */
  reset() {
    this.seen.clear();
    this.seenOrder = [];
    this.revisions.clear();
    this.counter = 0;
    this.vault = undefined;
  }

  private remember(id: string) {
    this.seen.add(id);
    this.seenOrder.push(id);
    while (this.seenOrder.length > MAX_REMEMBERED) {
      const oldest = this.seenOrder.shift();
      if (oldest) this.seen.delete(oldest);
    }
  }
}

export const appEvents = new EventStore();

/** Subscribe a component handler; the latest handler is always used. */
export function useAppEvent(handler: EventListener, filter?: EventFilter) {
  const handlerRef = useRef(handler);
  handlerRef.current = handler;
  const filterKey = JSON.stringify(filter ?? {});
  useEffect(() => {
    return appEvents.subscribe((event) => handlerRef.current(event), filter);
    // Filter contents are captured by filterKey.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [filterKey]);
}

/**
 * A counter that increments on matching events. Add it to an existing effect's
 * dependency list to reload that view without rewriting its loading logic.
 */
export function useEventVersion(filter?: EventFilter): number {
  const [version, setVersion] = useState(0);
  useAppEvent(() => setVersion((value) => value + 1), filter);
  return version;
}

/** True while `at` is newer than the revision currently shown. */
export function isStale(
  shown: number | undefined,
  resource: ResourceKind,
  resourceId?: string,
): boolean {
  if (shown === undefined) return false;
  const latest = appEvents.revisionOf(resource, resourceId);
  return latest !== undefined && latest > shown;
}

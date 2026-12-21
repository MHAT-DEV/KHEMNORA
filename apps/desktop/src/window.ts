// Native window bridge and the unsaved-work registry.
//
// Everything is guarded by `isTauri`: the same components render in a plain
// browser or in jsdom for tests, where window controls are simply inactive.

import { getCurrentWindow, type Window } from "@tauri-apps/api/window";
import { useEffect, useId, useRef } from "react";
import { api } from "./api";

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

let cached: Window | null = null;

/** The current native window, or null outside the Tauri webview. */
export function appWindow(): Window | null {
  if (!isTauri()) return null;
  if (!cached) cached = getCurrentWindow();
  return cached;
}

// ------------------------------------------------------------ unsaved work

type Listener = () => void;

export interface DirtySource {
  message: string;
  save?: () => Promise<void>;
}

const dirtySources = new Map<string, DirtySource>();
const listeners = new Set<Listener>();
let snapshot: string[] = [];

function publish() {
  snapshot = Array.from(dirtySources.values(), (entry) => entry.message);
  for (const listener of Array.from(listeners)) listener();
}

/**
 * Editors register themselves here while they hold unsaved input. The
 * titlebar close button, the native close request and the updater restart
 * all consult it, so the window can never be closed or restarted silently
 * over a draft.
 */
export const unsavedWork = {
  subscribe(listener: Listener): () => void {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  getSnapshot(): string[] {
    return snapshot;
  },
  set(source: string, message: string | null, save?: () => Promise<void>) {
    if (message) dirtySources.set(source, { message, save });
    else dirtySources.delete(source);
    publish();
  },
  clear() {
    if (dirtySources.size === 0) return;
    dirtySources.clear();
    publish();
  },
  /** Whether every dirty source can save itself without user input. */
  hasSave(): boolean {
    return Array.from(dirtySources.values()).every((entry) => entry.save != null);
  },
  /**
   * Save every dirty source in registration order. Throws on the first
   * failure, leaving the remaining entries registered so the restart stays
   * blocked and the dialog can show the error.
   */
  async saveAll(): Promise<void> {
    for (const [id, entry] of Array.from(dirtySources.entries())) {
      if (!entry.save) {
        throw new Error(`"${entry.message}" cannot be saved automatically`);
      }
      await entry.save();
      // Drop only the exact entry that was saved: a newer registration under
      // the same id must survive.
      if (dirtySources.get(id) === entry) dirtySources.delete(id);
      publish();
    }
  },
};

/** Register unsaved work for the lifetime of the calling component. */
export function useUnsavedChanges(
  dirty: boolean,
  message: string,
  save?: () => Promise<void>,
) {
  const id = useId();
  const saveRef = useRef(save);
  saveRef.current = save;
  const canSave = save != null;
  useEffect(() => {
    unsavedWork.set(
      id,
      dirty ? message : null,
      canSave ? () => saveRef.current!() : undefined,
    );
    return () => unsavedWork.set(id, null);
  }, [id, dirty, message, canSave]);
}

// ------------------------------------------------------- pending operations

// Writes and other critical operations register here until they settle. A
// restart must wait: killing the process mid-transaction could leave the
// vault lock or a transaction behind.

const pendingSources = new Map<string, string>();
const pendingListeners = new Set<Listener>();
let pendingSnapshot: string[] = [];
let pendingSequence = 0;

function publishPending() {
  pendingSnapshot = Array.from(pendingSources.values());
  for (const listener of Array.from(pendingListeners)) listener();
}

export const pendingWork = {
  subscribe(listener: Listener): () => void {
    pendingListeners.add(listener);
    return () => {
      pendingListeners.delete(listener);
    };
  },
  getSnapshot(): string[] {
    return pendingSnapshot;
  },
  /** Mark a critical operation started; the returned function releases it. */
  begin(label: string): () => void {
    const id = `pending-${++pendingSequence}`;
    pendingSources.set(id, label);
    publishPending();
    let released = false;
    return () => {
      if (released) return;
      released = true;
      pendingSources.delete(id);
      publishPending();
    };
  },
  async run<T>(label: string, task: () => Promise<T>): Promise<T> {
    const release = pendingWork.begin(label);
    try {
      return await task();
    } finally {
      release();
    }
  },
  clear() {
    if (pendingSources.size === 0) return;
    pendingSources.clear();
    publishPending();
  },
};

// ------------------------------------------------------ restart coordination

export type RestartPhase = "idle" | "confirm" | "saving" | "restarting";

export interface RestartState {
  phase: RestartPhase;
  dirty: string[];
  pending: string[];
  canSave: boolean;
  error: string | null;
}

const restartListeners = new Set<Listener>();
let restartState: RestartState = {
  phase: "idle",
  dirty: [],
  pending: [],
  canSave: false,
  error: null,
};

function publishRestart(next: Partial<RestartState> = {}) {
  restartState = { ...restartState, ...next };
  for (const listener of Array.from(restartListeners)) listener();
}

function restartSnapshot(error: string | null = null) {
  const dirty = unsavedWork.getSnapshot();
  return {
    dirty,
    pending: pendingWork.getSnapshot(),
    canSave: dirty.length > 0 && unsavedWork.hasSave(),
    error,
  };
}

async function performRestart(): Promise<void> {
  publishRestart({ phase: "restarting", error: null });
  try {
    await api.restartApp();
    // A real restart never returns. If the backend refuses (for example
    // because a vault lock is still held) fall back to a usable state
    // instead of leaving the UI stuck on "restarting".
    publishRestart({
      phase: "idle",
      dirty: [],
      pending: [],
      canSave: false,
      error: null,
    });
  } catch (error) {
    publishRestart({ phase: "confirm", ...restartSnapshot(String(error)) });
  }
}

/**
 * Single owner of updater-triggered restarts. It shares the unsaved-work and
 * pending-operation registries with the normal close path, so a restart can
 * never bypass them, and it accepts only one request at a time.
 */
export const restartRequest = {
  subscribe(listener: Listener): () => void {
    restartListeners.add(listener);
    return () => {
      restartListeners.delete(listener);
    };
  },
  getSnapshot(): RestartState {
    return restartState;
  },
  request() {
    if (restartState.phase !== "idle") return;
    if (
      unsavedWork.getSnapshot().length === 0 &&
      pendingWork.getSnapshot().length === 0
    ) {
      void performRestart();
      return;
    }
    publishRestart({ phase: "confirm", ...restartSnapshot() });
  },
  cancel() {
    if (restartState.phase !== "confirm") return;
    publishRestart({
      phase: "idle",
      dirty: [],
      pending: [],
      canSave: false,
      error: null,
    });
  },
  async saveAndRestart() {
    if (restartState.phase !== "confirm") return;
    publishRestart({ phase: "saving", error: null });
    try {
      await unsavedWork.saveAll();
    } catch (error) {
      publishRestart({ phase: "confirm", ...restartSnapshot(String(error)) });
      return;
    }
    if (pendingWork.getSnapshot().length > 0) {
      publishRestart({ phase: "confirm", ...restartSnapshot() });
      return;
    }
    await performRestart();
  },
  async discardAndRestart() {
    if (restartState.phase !== "confirm") return;
    if (pendingWork.getSnapshot().length > 0) {
      publishRestart({ ...restartSnapshot() });
      return;
    }
    unsavedWork.clear();
    await performRestart();
  },
};

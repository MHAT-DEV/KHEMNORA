import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { appEvents, useEventVersion, type AppEvent, type EmitInput } from "./events";

function memoryEvent(revision: number, id = "mem-1"): EmitInput {
  return {
    type: "memory.changed",
    origin: "desktop",
    resource: "memory",
    resourceId: id,
    revision,
  };
}

describe("EventStore", () => {
  beforeEach(() => appEvents.reset());

  it("publishes typed events with the active vault identity", () => {
    appEvents.setVault("C:/vaults/main");
    const event = appEvents.emit(memoryEvent(2));
    expect(event).not.toBeNull();
    expect(event?.vault).toBe("C:/vaults/main");
    expect(event?.id).toBeTruthy();
    expect(event?.at).toBeTruthy();
  });

  it("applies the same event at most once", () => {
    const seen: AppEvent[] = [];
    appEvents.subscribe((event) => seen.push(event));
    const input = { ...memoryEvent(2), id: "stable-id" };
    expect(appEvents.emit(input)).not.toBeNull();
    expect(appEvents.emit(input)).toBeNull();
    expect(seen).toHaveLength(1);
  });

  it("drops stale revisions for one resource and accepts newer ones", () => {
    const seen: number[] = [];
    appEvents.subscribe((event) => {
      if (event.revision !== undefined) seen.push(event.revision);
    });
    appEvents.emit(memoryEvent(3));
    expect(appEvents.emit(memoryEvent(2))).toBeNull();
    expect(appEvents.emit(memoryEvent(3))).toBeNull();
    appEvents.emit(memoryEvent(4));
    expect(seen).toEqual([3, 4]);
  });

  it("tracks revisions per resource id, not globally", () => {
    expect(appEvents.emit(memoryEvent(5, "mem-a"))).not.toBeNull();
    expect(appEvents.emit(memoryEvent(1, "mem-b"))).not.toBeNull();
    expect(appEvents.revisionOf("memory", "mem-a")).toBe(5);
    expect(appEvents.revisionOf("memory", "mem-b")).toBe(1);
  });

  it("filters by type, resource and resource id", () => {
    const matching: string[] = [];
    appEvents.subscribe(
      (event) => matching.push(event.type),
      { types: ["memory.deleted"], resources: ["memory"], resourceId: "mem-1" },
    );
    appEvents.emit(memoryEvent(1));
    appEvents.emit({ type: "document.changed", origin: "desktop", resource: "document" });
    appEvents.emit({
      type: "memory.deleted",
      origin: "desktop",
      resource: "memory",
      resourceId: "mem-2",
    });
    appEvents.emit({
      type: "memory.deleted",
      origin: "desktop",
      resource: "memory",
      resourceId: "mem-1",
    });
    expect(matching).toEqual(["memory.deleted"]);
  });

  it("forgets revision history when the vault changes", () => {
    appEvents.setVault("A");
    appEvents.emit(memoryEvent(5));
    appEvents.setVault("B");
    // The same id at a lower revision is valid in a different vault.
    expect(appEvents.emit(memoryEvent(1))).not.toBeNull();
  });

  it("keeps delivering when one subscriber throws", () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const delivered: string[] = [];
    appEvents.subscribe(() => {
      throw new Error("boom");
    });
    appEvents.subscribe((event) => delivered.push(event.type));
    appEvents.emit(memoryEvent(1));
    expect(delivered).toEqual(["memory.changed"]);
    expect(error).toHaveBeenCalled();
    error.mockRestore();
  });

  it("unsubscribes cleanly", () => {
    const listener = vi.fn();
    const stop = appEvents.subscribe(listener);
    stop();
    appEvents.emit(memoryEvent(1));
    expect(listener).not.toHaveBeenCalled();
  });
});

describe("useEventVersion", () => {
  beforeEach(() => appEvents.reset());

  it("increments only for matching events", () => {
    const { result } = renderHook(() =>
      useEventVersion({ resources: ["memory"] }),
    );
    expect(result.current).toBe(0);

    act(() => {
      appEvents.emit({
        type: "document.changed",
        origin: "desktop",
        resource: "document",
      });
    });
    expect(result.current).toBe(0);

    act(() => {
      appEvents.emit(memoryEvent(1));
    });
    expect(result.current).toBe(1);

    act(() => {
      appEvents.emit(memoryEvent(2));
    });
    expect(result.current).toBe(2);
  });

  it("stops listening after unmount", () => {
    const { result, unmount } = renderHook(() => useEventVersion());
    unmount();
    appEvents.emit(memoryEvent(1));
    // The hook is gone; its last value is frozen at zero.
    expect(result.current).toBe(0);
  });
});

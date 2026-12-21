import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { appEvents, type AppEvent } from "../events";
import { VaultSync } from "./VaultSync";

const apiMock = vi.hoisted(() => ({ vaultRevision: vi.fn() }));

vi.mock("../api", () => ({ api: apiMock }));

function revision(digest: string, sequence: number) {
  return { vault: "C:/vaults/main", schemaVersion: 7, sequence, digest };
}

async function tick(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

describe("VaultSync", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    appEvents.reset();
    apiMock.vaultRevision.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => false,
    });
  });

  it("publishes one reconciliation event when the digest changes", async () => {
    apiMock.vaultRevision
      .mockResolvedValueOnce(revision("A", 1))
      .mockResolvedValueOnce(revision("B", 2));
    const events: AppEvent[] = [];
    appEvents.subscribe((event) => events.push(event));

    render(<VaultSync intervalMs={1_000} />);
    await tick(0);
    expect(apiMock.vaultRevision).toHaveBeenCalledTimes(1);
    expect(events).toHaveLength(0);
    expect(screen.getByText("Live")).toBeInTheDocument();

    await tick(1_000);
    expect(apiMock.vaultRevision).toHaveBeenCalledTimes(2);
    expect(events).toHaveLength(1);
    expect(events[0].type).toBe("vault.changed");
    expect(events[0].digest).toBe("B");
    expect(events[0].sequence).toBe(2);
  });

  it("stays quiet when nothing changed", async () => {
    apiMock.vaultRevision.mockResolvedValue(revision("A", 1));
    const listener = vi.fn();
    appEvents.subscribe(listener);

    render(<VaultSync intervalMs={1_000} />);
    await tick(0);
    await tick(1_000);
    await tick(1_000);

    expect(apiMock.vaultRevision).toHaveBeenCalledTimes(3);
    expect(listener).not.toHaveBeenCalled();
  });

  it("pauses while the window is hidden and checks again when shown", async () => {
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => true,
    });
    apiMock.vaultRevision.mockResolvedValue(revision("A", 1));

    render(<VaultSync intervalMs={1_000} />);
    await tick(0);
    await tick(1_000);
    expect(apiMock.vaultRevision).not.toHaveBeenCalled();

    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => false,
    });
    document.dispatchEvent(new Event("visibilitychange"));
    await tick(0);
    expect(apiMock.vaultRevision).toHaveBeenCalledTimes(1);
  });

  it("reports offline when the vault cannot be reached", async () => {
    apiMock.vaultRevision.mockRejectedValue("no vault open");
    render(<VaultSync intervalMs={1_000} />);
    await tick(0);
    expect(screen.getByText("Offline")).toBeInTheDocument();
  });
});

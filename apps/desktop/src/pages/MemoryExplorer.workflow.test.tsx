import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { appEvents, type AppEvent } from "../events";
import { ToastProvider } from "../components/Toast";
import type { Memory, MemoryDetail } from "../types";
import MemoryExplorer from "./MemoryExplorer";

const apiMock = vi.hoisted(() => ({
  listMemories: vi.fn(),
  getMemory: vi.fn(),
  createMemory: vi.fn(),
  updateMemory: vi.fn(),
  archiveMemory: vi.fn(),
  deleteMemory: vi.fn(),
  qualityRelatedMemories: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const memory: Memory = {
  id: "mem-1234567890",
  kind: "semantic",
  content: "Deploy keys rotate every 90 days.",
  abstraction: "Key rotation",
  cue_anchors: ["deploy"],
  confidence: 0.9,
  verification: "verified",
  importance: 0.7,
  valid_from: null,
  valid_to: null,
  created_at: "2026-01-02T03:04:05Z",
  updated_at: "2026-01-03T03:04:05Z",
  archived_at: null,
  revision: 2,
  tags: ["security"],
  metadata: {},
};

function detailOf(value: Memory): MemoryDetail {
  return { memory: value, sources: [], revisions: [] };
}

function renderExplorer() {
  return render(
    <ToastProvider>
      <MemoryExplorer />
    </ToastProvider>,
  );
}

describe("MemoryExplorer workflows", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    appEvents.reset();
    apiMock.listMemories.mockResolvedValue([memory]);
    apiMock.getMemory.mockResolvedValue(detailOf(memory));
    apiMock.deleteMemory.mockResolvedValue(true);
    apiMock.qualityRelatedMemories.mockResolvedValue({ rows: [], scanned: 0, bounded: false, classified: 0, offset: 0, scanLimit: 1000, available: 0, omitted: 0, nextOffset: null, snapshot: "empty", changed: false, digest: { topic: "", statements: [], sourceIds: [], conflicts: [], gaps: [], bounded: false } });
  });

  it("refreshes the list when another process changes the vault", async () => {
    renderExplorer();
    await screen.findByText(memory.content);

    apiMock.listMemories.mockResolvedValue([
      { ...memory, content: "Changed by the CLI", revision: 3 },
    ]);
    act(() => {
      appEvents.emit({
        type: "vault.changed",
        origin: "sync",
        resource: "vault",
        sequence: 2,
        digest: "B",
      });
    });

    expect(await screen.findByText("Changed by the CLI")).toBeInTheDocument();
    expect(apiMock.listMemories).toHaveBeenCalledTimes(2);
  });

  it("keeps the create dialog and its values when the write fails", async () => {
    renderExplorer();
    await screen.findByText(memory.content);
    const published: AppEvent[] = [];
    appEvents.subscribe((event) => published.push(event));

    fireEvent.click(screen.getByRole("button", { name: "Add knowledge" }));
    fireEvent.change(screen.getByLabelText("Content"), {
      target: { value: "A fact worth keeping" },
    });
    apiMock.createMemory.mockRejectedValueOnce("disk full");
    fireEvent.click(screen.getByRole("button", { name: "Create memory" }));

    expect(await screen.findByText("disk full")).toBeInTheDocument();
    expect(screen.getByLabelText("Content")).toHaveValue("A fact worth keeping");
    // No event is published for a failed write.
    expect(published).toHaveLength(0);

    const created = { ...memory, id: "mem-new", revision: 1, content: "A fact worth keeping" };
    apiMock.createMemory.mockResolvedValue(created);
    apiMock.getMemory.mockResolvedValue(detailOf(created));
    fireEvent.click(screen.getByRole("button", { name: "Create memory" }));

    await waitFor(() => expect(apiMock.getMemory).toHaveBeenCalledWith("mem-new"));
    expect(published.some((event) => event.resourceId === "mem-new")).toBe(true);
  });

  it("preserves a conflicting edit and reloads the newer revision explicitly", async () => {
    renderExplorer();
    fireEvent.click(await screen.findByText(memory.content));
    fireEvent.click(await screen.findByRole("button", { name: "Edit" }));

    fireEvent.change(screen.getByLabelText("Content"), {
      target: { value: "My local edit" },
    });
    apiMock.updateMemory.mockRejectedValueOnce(
      "memory mem-1234567890 changed since it was opened (expected revision 2, current revision 3); reload it and apply the edit again",
    );
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));

    expect(await screen.findByText("A newer revision exists")).toBeInTheDocument();
    // The draft is never overwritten by the newer server state.
    expect(screen.getByLabelText("Content")).toHaveValue("My local edit");

    apiMock.getMemory.mockResolvedValue(
      detailOf({ ...memory, revision: 3, content: "Server version" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    await waitFor(() =>
      expect(screen.getByLabelText("Content")).toHaveValue("Server version"),
    );

    apiMock.updateMemory.mockResolvedValueOnce({
      ...memory,
      revision: 4,
      content: "Server version",
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(apiMock.updateMemory).toHaveBeenLastCalledWith(
        memory.id,
        expect.objectContaining({ expectedRevision: 3 }),
      ),
    );
  });

  it("asks before discarding a typed draft and keeps it on request", async () => {
    renderExplorer();
    await screen.findByText(memory.content);
    fireEvent.click(screen.getByRole("button", { name: "Add knowledge" }));
    fireEvent.change(screen.getByLabelText("Content"), {
      target: { value: "Draft that would be lost" },
    });

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    const prompt = await screen.findByRole("dialog", {
      name: "Discard unsaved changes?",
    });
    fireEvent.click(within(prompt).getByRole("button", { name: "Cancel" }));
    expect(screen.getByLabelText("Content")).toHaveValue("Draft that would be lost");

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    const again = await screen.findByRole("dialog", {
      name: "Discard unsaved changes?",
    });
    fireEvent.click(within(again).getByRole("button", { name: "Discard" }));
    await waitFor(() =>
      expect(screen.queryByLabelText("Content")).not.toBeInTheDocument(),
    );
  });

  it("closes a clean draft without asking", async () => {
    renderExplorer();
    await screen.findByText(memory.content);
    fireEvent.click(screen.getByRole("button", { name: "Add knowledge" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() =>
      expect(screen.queryByLabelText("Content")).not.toBeInTheDocument(),
    );
    expect(
      screen.queryByRole("dialog", { name: "Discard unsaved changes?" }),
    ).not.toBeInTheDocument();
  });

  it("requires confirmation before a permanent delete", async () => {
    renderExplorer();
    fireEvent.click(await screen.findByText(memory.content));

    fireEvent.click(await screen.findByRole("button", { name: "Delete permanently" }));
    expect(apiMock.deleteMemory).not.toHaveBeenCalled();
    expect(
      screen.getByText(
        /This cannot be undone\. The memory, its evidence and its revision history/,
      ),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(apiMock.deleteMemory).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
    const dialog = screen.getByRole("dialog", {
      name: "Delete this knowledge permanently?",
    });
    fireEvent.click(
      within(dialog).getByRole("button", { name: "Delete permanently" }),
    );
    await waitFor(() =>
      expect(apiMock.deleteMemory).toHaveBeenCalledWith(memory.id, true),
    );
  });
});

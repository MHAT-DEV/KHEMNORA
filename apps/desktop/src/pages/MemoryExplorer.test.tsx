import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Memory, MemoryDetail } from "../types";
import { ToastProvider } from "../components/Toast";
import MemoryExplorer from "./MemoryExplorer";

const apiMock = vi.hoisted(() => ({
  listMemories: vi.fn(),
  getMemory: vi.fn(),
  createMemory: vi.fn(),
  updateMemory: vi.fn(),
  archiveMemory: vi.fn(),
  qualityRelatedMemories: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const memory: Memory = {
  id: "mem-1234567890",
  kind: "semantic",
  content: "SQLite WAL mode improves concurrent reads. Thai check: หน่วยความจำ",
  abstraction: "WAL concurrency",
  cue_anchors: ["sqlite", "wal"],
  confidence: 0.9,
  verification: "verified",
  importance: 0.7,
  valid_from: null,
  valid_to: null,
  created_at: "2026-01-02T03:04:05Z",
  updated_at: "2026-01-03T03:04:05Z",
  archived_at: null,
  revision: 2,
  tags: ["database", "sqlite"],
  metadata: { origin: "test" },
};

const detail: MemoryDetail = {
  memory,
  sources: [
    {
      id: 1,
      memory_id: memory.id,
      document_id: "doc-1234567890",
      locator: "p. 4",
      quote: "WAL allows readers with a writer.",
      created_at: "2026-01-02T03:04:05Z",
    },
  ],
  revisions: [],
};

describe("MemoryExplorer", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.listMemories.mockResolvedValue([memory]);
    apiMock.getMemory.mockResolvedValue(detail);
    apiMock.qualityRelatedMemories.mockResolvedValue({ rows: [], scanned: 0, bounded: false, classified: 0, offset: 0, scanLimit: 1000, available: 0, omitted: 0, nextOffset: null, snapshot: "empty", changed: false, digest: { topic: "", statements: [], sourceIds: [], conflicts: [], gaps: [], bounded: false } });
  });

  function renderExplorer() {
    return render(
      <ToastProvider>
        <MemoryExplorer />
      </ToastProvider>,
    );
  }

  it("lists memories and opens the detail pane", async () => {
    renderExplorer();

    fireEvent.click(await screen.findByText(memory.content));

    expect(await screen.findByText(memory.id)).toBeInTheDocument();
    expect(apiMock.getMemory).toHaveBeenCalledWith(memory.id);
    expect(screen.getByText("WAL allows readers with a writer.")).toBeInTheDocument();
    expect(apiMock.listMemories).toHaveBeenCalledWith(
      expect.objectContaining({ includeArchived: false, limit: 20, offset: 0 }),
    );
  });

  it("confirms before archiving a memory", async () => {
    apiMock.archiveMemory.mockResolvedValue(memory);
    renderExplorer();

    fireEvent.click(await screen.findByText(memory.content));
    await screen.findByText(memory.id);

    fireEvent.click(screen.getByRole("button", { name: "Archive" }));
    expect(apiMock.archiveMemory).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Archive memory" }));

    await waitFor(() => expect(apiMock.archiveMemory).toHaveBeenCalledWith(memory.id));
    expect(await screen.findByText("Memory archived.")).toBeInTheDocument();
  });

  it("offers row actions from the shared context menu", async () => {
    renderExplorer();

    fireEvent.contextMenu(await screen.findByText(memory.content), {
      clientX: 40,
      clientY: 60,
    });
    expect(screen.getByRole("menu", { name: "Memory actions" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("menuitem", { name: "Archive" }));
    expect(
      await screen.findByRole("dialog", { name: "Archive this knowledge?" }),
    ).toBeInTheDocument();
    expect(apiMock.archiveMemory).not.toHaveBeenCalled();
  });
});

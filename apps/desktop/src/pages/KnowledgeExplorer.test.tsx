import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import KnowledgeExplorer from "./KnowledgeExplorer";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type { Memory } from "../types";

vi.mock("../api", () => ({
  api: {
    entityClusters: vi.fn(),
    isolatedMemories: vi.fn(),
    entityMemories: vi.fn(),
    graph: vi.fn(),
    qualityRelatedMemories: vi.fn(),
    graphConnection: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

function memory(id: string, content: string): Memory {
  return {
    id,
    kind: "semantic",
    content,
    abstraction: null,
    cue_anchors: [],
    confidence: 0.5,
    verification: "unverified",
    importance: 0.5,
    valid_from: null,
    valid_to: null,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-02T00:00:00Z",
    archived_at: null,
    revision: 1,
    tags: [],
    metadata: null,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMock.entityClusters.mockResolvedValue([
    {
      entity: {
        id: "ent_1",
        name: "Release train",
        entity_type: "concept",
        description: null,
        aliases: [],
        created_at: "2026-01-01T00:00:00Z",
        updated_at: "2026-01-01T00:00:00Z",
        metadata: null,
      },
      memory_count: 2,
    },
  ]);
  apiMock.isolatedMemories.mockResolvedValue([
    memory("mem_9", "Espresso needs a fine grind."),
  ]);
  apiMock.entityMemories.mockResolvedValue([
    memory("mem_1", "The release train departs Friday."),
  ]);
  apiMock.graph.mockResolvedValue({
    root: "ent_1",
    depth: 1,
    entities: [],
    relationships: [],
  });
  apiMock.qualityRelatedMemories.mockResolvedValue({
    rows: [
      {
        memoryId: "mem_2",
        kind: "semantic",
        relation: "complementary",
        certainty: "candidate",
        confidence: 0.6,
        excerpt: "The northern line also uses the platform.",
        createdAt: "2026-01-01T00:00:00Z",
        evidence: ["shared entities: Release train"],
        claimIds: [],
      },
    ],
    scanned: 3,
    bounded: false,
    classified: 1,
    offset: 0,
    scanLimit: 1000,
    available: 3,
    omitted: 0,
    nextOffset: null,
    snapshot: "explorer-snapshot",
    changed: false,
    digest: { topic: "release train", statements: [], sourceIds: [], conflicts: [], gaps: [], bounded: false },
  });
  apiMock.graphConnection.mockResolvedValue({
    found: true,
    from_memory_id: "mem_1",
    to_memory_id: "mem_2",
    path: [
      { node: "memory", id: "mem_1", label: "The release train departs Friday." },
      { node: "entity", id: "ent_1", label: "Release train" },
      { node: "memory", id: "mem_2", label: "The northern line also uses the platform." },
    ],
    shared_entities: ["Release train"],
    visited_nodes: 4,
    bounded: false,
  });
});

function renderExplorer() {
  return render(
    <LanguageProvider>
      <KnowledgeExplorer />
    </LanguageProvider>,
  );
}

describe("KnowledgeExplorer", () => {
  it("shows entity clusters and isolated memories", async () => {
    renderExplorer();
    expect(await screen.findByRole("button", { name: "Release train" })).toBeInTheDocument();
    expect(screen.getByText("2 memories")).toBeInTheDocument();
    expect(screen.getByText("Espresso needs a fine grind.")).toBeInTheDocument();
  });

  it("connects a memory to a related one through the graph", async () => {
    renderExplorer();
    fireEvent.click(await screen.findByRole("button", { name: "Release train" }));
    fireEvent.click(await screen.findByRole("button", { name: "Inspect" }));
    expect(await screen.findByText("Complementary")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Why connected/ }));

    await waitFor(() =>
      expect(apiMock.graphConnection).toHaveBeenCalledWith("mem_1", "mem_2", 4, 500),
    );
    expect(await screen.findByText(/Connection path to/)).toBeInTheDocument();
    expect(
      screen.getAllByText("The northern line also uses the platform.").length,
    ).toBeGreaterThan(1);
  });
});

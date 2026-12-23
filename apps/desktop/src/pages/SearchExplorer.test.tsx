import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Memory, RetrievalHit, RetrievalResult } from "../types";
import SearchExplorer from "./SearchExplorer";

const apiMock = vi.hoisted(() => ({
  search: vi.fn(),
  embeddingInfo: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const memory: Memory = {
  id: "mem-search-1",
  kind: "procedural",
  content: "Run the migration before starting the desktop app.",
  abstraction: "Migration order",
  cue_anchors: ["migration"],
  confidence: 0.8,
  verification: "user_provided",
  importance: 0.6,
  valid_from: null,
  valid_to: null,
  created_at: "2026-02-01T10:00:00Z",
  updated_at: "2026-02-02T10:00:00Z",
  archived_at: null,
  revision: 1,
  tags: ["desktop", "migration"],
  metadata: null,
};

const hit: RetrievalHit = {
  memory,
  score: 0.87,
  channels: ["fts", "vector"],
  fts_rank: -1.2,
  vector_similarity: 0.81,
  graph_score: null,
  entity_matches: ["Acme Corporation"],
  sources: [],
};

const result: RetrievalResult = {
  hits: [hit],
  candidate_count: 4,
  expanded_entities: [],
  adaptive_expanded: false,
};

describe("SearchExplorer", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.search.mockResolvedValue(result);
    apiMock.embeddingInfo.mockResolvedValue({
      installed: false,
      status: { provider: "hashing" },
    });
  });

  it("offers contextual model discovery only while the lexical fallback is active", async () => {
    const { unmount } = render(<SearchExplorer />);
    expect(await screen.findByText(/lexical fallback/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Find models" }),
    ).toBeInTheDocument();
    unmount();

    apiMock.embeddingInfo.mockResolvedValue({
      installed: true,
      status: { provider: "neural" },
    });
    render(<SearchExplorer />);
    await waitFor(() =>
      expect(screen.queryByText(/lexical fallback/)).toBeNull(),
    );
  });

  it("submits the query and renders results with channels", async () => {
    render(<SearchExplorer />);

    fireEvent.change(screen.getByPlaceholderText("Search memories…"), {
      target: { value: "migration" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Search" }));

    expect(await screen.findByText(memory.content)).toBeInTheDocument();
    expect(screen.getByText("fts")).toBeInTheDocument();
    expect(screen.getByText("vector")).toBeInTheDocument();
    expect(screen.getByText("0.870")).toBeInTheDocument();
    expect(screen.getByText("Why this result")).toBeInTheDocument();
    expect(
      screen.getByText("shared entities: Acme Corporation"),
    ).toBeInTheDocument();
    expect(screen.getByText("semantic similarity 0.810")).toBeInTheDocument();

    await waitFor(() =>
      expect(apiMock.search).toHaveBeenCalledWith(
        expect.objectContaining({
          text: "migration",
          includeArchived: false,
          graphExpand: true,
          adaptive: true,
          rerank: true,
          includeSources: true,
          limit: 10,
        }),
      ),
    );
  });
});

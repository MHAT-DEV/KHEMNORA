import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { RelatedKnowledgePanel } from "./RelatedKnowledgePanel";
import { api } from "../api";
import { LanguageProvider } from "../i18n";

vi.mock("../api", () => ({
  api: {
    qualityRelatedMemories: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

function renderPanel(onOpenMemory?: (id: string) => void) {
  return render(
    <LanguageProvider>
      <RelatedKnowledgePanel memoryId="mem_1" onOpenMemory={onOpenMemory} />
    </LanguageProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMock.qualityRelatedMemories.mockResolvedValue({
    rows: [
      {
        memoryId: "mem_2",
        kind: "semantic",
        relation: "complementary",
        certainty: "candidate",
        confidence: 0.7,
        excerpt: "The release train also stops at platform two.",
        createdAt: "2026-01-01T00:00:00Z",
        evidence: ["shared entities: release train"],
        claimIds: ["claim_1"],
      },
    ],
    scanned: 5,
    bounded: false,
    classified: 1,
    offset: 0,
    scanLimit: 1000,
    available: 5,
    omitted: 0,
    nextOffset: null,
    snapshot: "test-snapshot",
    changed: false,
    digest: { topic: "release train", statements: [], sourceIds: [], conflicts: [], gaps: [], bounded: false },
  });
});

describe("RelatedKnowledgePanel", () => {
  it("fetches and lists related memories with evidence", async () => {
    renderPanel();
    await waitFor(() =>
      expect(apiMock.qualityRelatedMemories).toHaveBeenCalledWith("mem_1", 20, 0),
    );
    expect(await screen.findByText("Complementary")).toBeInTheDocument();
    expect(
      screen.getByText("The release train also stops at platform two."),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Summarize page/ }),
    ).toBeInTheDocument();
  });

  it("reports an empty related set", async () => {
    apiMock.qualityRelatedMemories.mockResolvedValue({
      rows: [],
      scanned: 0,
      bounded: false,
      classified: 0,
      offset: 0,
      scanLimit: 1000,
      available: 0,
      omitted: 0,
      nextOffset: null,
      snapshot: "empty-snapshot",
      changed: false,
      digest: { topic: "release train", statements: [], sourceIds: [], conflicts: [], gaps: [], bounded: false },
    });
    renderPanel();
    expect(await screen.findByText("No related memories were found.")).toBeInTheDocument();
  });

  it("restarts paging when the ranked list changed between requests", async () => {
    const row = {
      memoryId: "mem_2",
      kind: "semantic",
      relation: "complementary" as const,
      certainty: "candidate" as const,
      confidence: 0.7,
      excerpt: "The release train also stops at platform two.",
      createdAt: "2026-01-01T00:00:00Z",
      evidence: ["shared entities: release train"],
      claimIds: ["claim_1"],
    };
    const digest = {
      topic: "release train",
      statements: [],
      sourceIds: [],
      conflicts: [],
      gaps: [],
      bounded: false,
    };
    apiMock.qualityRelatedMemories
      .mockResolvedValueOnce({
        rows: [row],
        scanned: 5,
        bounded: false,
        classified: 2,
        offset: 0,
        scanLimit: 1000,
        available: 5,
        omitted: 0,
        nextOffset: 1,
        snapshot: "old",
        changed: false,
        digest,
      })
      .mockResolvedValueOnce({
        rows: [],
        scanned: 5,
        bounded: false,
        classified: 2,
        offset: 1,
        scanLimit: 1000,
        available: 5,
        omitted: 0,
        nextOffset: null,
        snapshot: "new",
        changed: true,
        digest,
      })
      .mockResolvedValueOnce({
        rows: [row],
        scanned: 5,
        bounded: false,
        classified: 1,
        offset: 0,
        scanLimit: 1000,
        available: 5,
        omitted: 0,
        nextOffset: null,
        snapshot: "new",
        changed: false,
        digest,
      });

    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: /Show more related/ }));
    await waitFor(() =>
      expect(apiMock.qualityRelatedMemories).toHaveBeenNthCalledWith(
        2,
        "mem_1",
        20,
        1,
        "old",
      ),
    );
    expect(
      await screen.findByText(/reloaded from the first page/),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(apiMock.qualityRelatedMemories).toHaveBeenNthCalledWith(3, "mem_1", 20, 0),
    );
  });
});

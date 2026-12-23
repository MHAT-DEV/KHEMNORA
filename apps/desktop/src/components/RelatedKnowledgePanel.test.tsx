import { render, screen, waitFor } from "@testing-library/react";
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
  apiMock.qualityRelatedMemories.mockResolvedValue([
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
  ]);
});

describe("RelatedKnowledgePanel", () => {
  it("fetches and lists related memories with evidence", async () => {
    renderPanel();
    await waitFor(() =>
      expect(apiMock.qualityRelatedMemories).toHaveBeenCalledWith("mem_1", 20),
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
    apiMock.qualityRelatedMemories.mockResolvedValue([]);
    renderPanel();
    expect(await screen.findByText("No related memories were found.")).toBeInTheDocument();
  });
});

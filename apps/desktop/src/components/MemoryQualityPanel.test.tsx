import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryQualityPanel } from "./MemoryQualityPanel";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type { QualityIssue, QualityScanReport } from "../types";

vi.mock("../api", () => ({
  api: {
    qualityScan: vi.fn(),
    qualityDecide: vi.fn(),
    qualityReopen: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

const issue: QualityIssue = {
  id: "duplicate:mem_1,mem_2",
  kind: "duplicate",
  certainty: "definite",
  confidence: 1,
  memoryIds: ["mem_1", "mem_2"],
  claimIds: [],
  title: "2 identical memories",
  explanation: "These memories have byte-identical content.",
  evidence: ["normalized key: same"],
  decision: null,
};

function report(overrides: Partial<QualityScanReport> = {}): QualityScanReport {
  return {
    issues: [issue],
    duplicateGroups: 1,
    nearPairs: 0,
    claimPairs: 0,
    provenanceMemories: 2,
    bounded: false,
    byKind: { duplicate: 1 },
    ...overrides,
  };
}

function renderPanel(onOpenMemory?: (id: string) => void) {
  return render(
    <LanguageProvider>
      <MemoryQualityPanel onOpenMemory={onOpenMemory} />
    </LanguageProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMock.qualityScan.mockResolvedValue(report());
  apiMock.qualityDecide.mockResolvedValue({
    issueId: issue.id,
    kind: issue.kind,
    memoryIds: issue.memoryIds,
    status: "resolved",
    note: null,
    actor: "desktop",
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
  });
});

describe("MemoryQualityPanel", () => {
  it("records a decision and rescans without editing memories", async () => {
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Resolve" }));

    await waitFor(() =>
      expect(apiMock.qualityDecide).toHaveBeenCalledWith(issue.id, "resolved"),
    );
    expect(apiMock.qualityScan).toHaveBeenCalledTimes(2);
  });

  it("opens an affected memory through the callback", async () => {
    const open = vi.fn();
    renderPanel(open);
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Open memory mem_1" }));

    expect(open).toHaveBeenCalledWith("mem_1");
  });

  it("shows an empty state instead of a fake issue", async () => {
    apiMock.qualityScan.mockResolvedValue(
      report({ issues: [], duplicateGroups: 0, provenanceMemories: 0, byKind: {} }),
    );
    renderPanel();
    expect(await screen.findByText("No quality issues found.")).toBeInTheDocument();
  });
});

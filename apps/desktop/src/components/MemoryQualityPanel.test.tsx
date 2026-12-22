import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryQualityPanel } from "./MemoryQualityPanel";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type {
  Memory,
  MemoryDetail,
  MemoryPairAssessment,
  QualityIssue,
  QualityScanReport,
} from "../types";

vi.mock("../api", () => ({
  api: {
    qualityScan: vi.fn(),
    qualityDecide: vi.fn(),
    qualityReopen: vi.fn(),
    qualityAiCompare: vi.fn(),
    memoryAiCancel: vi.fn(),
    getMemory: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

const issue: QualityIssue = {
  id: "duplicate:mem_1,mem_2",
  kind: "duplicate",
  certainty: "definite",
  assessment: "exact_duplicate",
  confidence: 1,
  memoryIds: ["mem_1", "mem_2"],
  claimIds: [],
  title: "2 identical memories",
  explanation: "These memories have byte-identical content.",
  evidence: ["normalized key: same"],
  decision: null,
};

const nearIssue: QualityIssue = {
  ...issue,
  id: "near_duplicate:mem_3,mem_4",
  kind: "near_duplicate",
  certainty: "candidate",
  assessment: "near_duplicate",
  confidence: 0.62,
  memoryIds: ["mem_3", "mem_4"],
  title: "Similar memories",
  explanation: "Content similarity 0.62; review before merging.",
  evidence: ["shared terms: backup"],
};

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
    revision: 2,
    tags: ["test"],
    metadata: null,
  };
}

function detail(id: string, content: string): MemoryDetail {
  return { memory: memory(id, content), sources: [], revisions: [] };
}

function report(overrides: Partial<QualityScanReport> = {}): QualityScanReport {
  return {
    issues: [issue],
    openTotal: 1,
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
  apiMock.getMemory.mockImplementation((id: string) =>
    Promise.resolve(detail(id, `${id} content`)),
  );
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
      report({
        issues: [],
        openTotal: 0,
        duplicateGroups: 0,
        provenanceMemories: 0,
        byKind: {},
      }),
    );
    renderPanel();
    expect(await screen.findByText("No quality issues found.")).toBeInTheDocument();
  });

  it("filters by issue type without losing the other issue", async () => {
    apiMock.qualityScan.mockResolvedValue(
      report({ issues: [issue, nearIssue], openTotal: 2 }),
    );
    renderPanel();
    await screen.findByText(issue.title);
    expect(screen.getByText(nearIssue.title)).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Issue type"), {
      target: { value: "near_duplicate" },
    });

    expect(screen.queryByText(issue.title)).not.toBeInTheDocument();
    expect(screen.getByText(nearIssue.title)).toBeInTheDocument();
  });

  it("compares the two source records side by side on demand", async () => {
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare memories" }));

    expect(await screen.findByText("mem_1 content")).toBeInTheDocument();
    expect(await screen.findByText("mem_2 content")).toBeInTheDocument();
    expect(apiMock.getMemory).toHaveBeenCalledWith("mem_1");
    expect(apiMock.getMemory).toHaveBeenCalledWith("mem_2");
  });

  it("runs one explicit AI comparison and marks it advisory", async () => {
    apiMock.qualityAiCompare.mockResolvedValue({
      leftId: "mem_1",
      rightId: "mem_2",
      relation: "same_fact",
      confidence: 0.7,
      evidence: ["Both memories name the same deployment."],
      model: "test-model",
    });
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare with AI" }));

    expect(await screen.findByText("Same fact")).toBeInTheDocument();
    expect(screen.getByText("AI-assisted suggestion")).toBeInTheDocument();
    expect(screen.getByText("Model test-model")).toBeInTheDocument();
    expect(
      screen.getByText("Both memories name the same deployment."),
    ).toBeInTheDocument();
    expect(apiMock.qualityAiCompare).toHaveBeenCalledWith(issue.id);
    expect(apiMock.qualityDecide).not.toHaveBeenCalled();
  });

  it("can stop a running AI comparison", async () => {
    let finish: (value: MemoryPairAssessment) => void = () => {};
    apiMock.qualityAiCompare.mockImplementation(
      () =>
        new Promise<MemoryPairAssessment>((resolve) => {
          finish = resolve;
        }),
    );
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare with AI" }));
    fireEvent.click(await screen.findByRole("button", { name: "Stop" }));

    expect(apiMock.memoryAiCancel).toHaveBeenCalledTimes(1);
    finish({
      leftId: "mem_1",
      rightId: "mem_2",
      relation: "uncertain",
      confidence: 0.2,
      evidence: ["Text is not enough."],
      model: "test-model",
    });
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument(),
    );
  });
});

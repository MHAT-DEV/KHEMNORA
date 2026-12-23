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
    qualityRelatedMemories: vi.fn(),
    qualitySupersede: vi.fn(),
    qualityUnsupersede: vi.fn(),
    memoryAiSummarize: vi.fn(),
    memoryAiCancel: vi.fn(),
    memoryAiStatus: vi.fn(),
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
  apiMock.memoryAiStatus.mockResolvedValue({
    available: true,
    provider: "local",
    model: "test-model",
    modelPath: null,
    reason: null,
  });
});

describe("MemoryQualityPanel", () => {
  it("records a decision and rescans without editing memories", async () => {
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Resolve" }));

    await waitFor(() =>
      expect(apiMock.qualityDecide).toHaveBeenCalledWith(
        issue.id,
        "resolved",
        undefined,
      ),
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
      quotes: [],
      model: "test-model",
    });
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare with AI" }));

    expect(await screen.findByText("Same fact")).toBeInTheDocument();
    expect(screen.getByText("AI-assisted suggestion")).toBeInTheDocument();
    expect(screen.getAllByText("Model test-model").length).toBeGreaterThan(0);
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
      quotes: [],
      model: "test-model",
    });
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument(),
    );
  });

  it("stores an optional note with the decision", async () => {
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.change(screen.getByLabelText("Decision note"), {
      target: { value: "checked the source record" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Resolve" }));

    await waitFor(() =>
      expect(apiMock.qualityDecide).toHaveBeenCalledWith(
        issue.id,
        "resolved",
        "checked the source record",
      ),
    );
  });

  it("disables AI comparison when no local model is available", async () => {
    apiMock.memoryAiStatus.mockResolvedValue({
      available: false,
      provider: "none",
      model: "",
      modelPath: null,
      reason: "no AI provider configured",
    });
    renderPanel();
    await screen.findByText(issue.title);

    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Compare with AI" }),
      ).toBeDisabled(),
    );
    expect(screen.getByText(/not available/)).toBeInTheDocument();
  });

  it("shows a stopped comparison as a notice, not an error", async () => {
    apiMock.qualityAiCompare.mockRejectedValue(
      "cancelled: local generation was cancelled",
    );
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare with AI" }));

    expect(
      await screen.findByText(
        "The AI comparison was stopped. Nothing was saved.",
      ),
    ).toBeInTheDocument();
  });

  it("keeps AI suggestions advisory and lets the user discard them", async () => {
    apiMock.qualityAiCompare.mockResolvedValue({
      leftId: "mem_1",
      rightId: "mem_2",
      relation: "same_fact",
      confidence: 0.7,
      evidence: ["Both memories name the same deployment."],
      quotes: [{ memoryId: "mem_1", text: "deploy on Friday" }],
      model: "test-model",
    });
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare with AI" }));
    await screen.findByText("Same fact");
    expect(screen.getByText(/deploy on Friday/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Use as note" }));
    expect(screen.getByLabelText("Decision note")).toHaveValue(
      "AI-assisted suggestion: Same fact (0.70, test-model)",
    );

    fireEvent.click(screen.getByRole("button", { name: "Discard suggestion" }));
    expect(screen.queryByText("Same fact")).not.toBeInTheDocument();
    expect(apiMock.qualityDecide).not.toHaveBeenCalled();
  });

  it("offers a retry after a failed comparison", async () => {
    apiMock.qualityAiCompare
      .mockRejectedValueOnce("provider error: model returned invalid JSON")
      .mockResolvedValueOnce({
        leftId: "mem_1",
        rightId: "mem_2",
        relation: "conflict",
        confidence: 0.6,
        evidence: ["The dates differ."],
        quotes: [],
        model: "test-model",
      });
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare with AI" }));
    fireEvent.click(await screen.findByRole("button", { name: "Retry comparison" }));

    expect(await screen.findByText("Conflict")).toBeInTheDocument();
    expect(apiMock.qualityAiCompare).toHaveBeenCalledTimes(2);
  });

  it("copies the advisory comparison report", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    apiMock.qualityAiCompare.mockResolvedValue({
      leftId: "mem_1",
      rightId: "mem_2",
      relation: "same_fact",
      confidence: 0.7,
      evidence: ["Both memories name the same deployment."],
      quotes: [{ memoryId: "mem_1", text: "deploy on Friday" }],
      model: "test-model",
    });
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Compare with AI" }));
    fireEvent.click(await screen.findByRole("button", { name: "Copy report" }));

    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    const copied = writeText.mock.calls[0][0] as string;
    expect(copied).toContain("Same fact");
    expect(copied).toContain("Both memories name the same deployment.");
    expect(copied).toContain("deploy on Friday");
    expect(
      await screen.findByRole("button", { name: "Report copied" }),
    ).toBeInTheDocument();
  });

  it("explores related knowledge and summarizes the group with its sources", async () => {
    apiMock.qualityRelatedMemories.mockResolvedValue({
      rows: [
        {
          memoryId: "mem_2",
          kind: "semantic",
          relation: "same_fact",
          certainty: "definite",
          confidence: 1,
          excerpt: "The release train departs Friday.",
          createdAt: "2026-01-01T00:00:00Z",
          evidence: ["content is identical after whitespace normalization"],
          claimIds: [],
        },
        {
          memoryId: "mem_3",
          kind: "semantic",
          relation: "possible_conflict",
          certainty: "candidate",
          confidence: 0.7,
          excerpt: "The release train departs Saturday.",
          createdAt: "2026-01-02T00:00:00Z",
          evidence: ["claim A: train departs Friday"],
          claimIds: ["claim_1", "claim_2"],
        },
      ],
      scanned: 7,
      bounded: false,
      classified: 2,
      offset: 0,
      scanLimit: 1000,
      available: 7,
      omitted: 0,
      nextOffset: null,
      snapshot: "quality-snapshot",
      changed: false,
      digest: { topic: "release train", statements: [], sourceIds: [], conflicts: [], gaps: [], bounded: false },
    });
    apiMock.memoryAiSummarize.mockResolvedValue({
      summary: "The release train schedule changed.",
      includedIds: ["mem_1", "mem_2"],
      omittedIds: ["mem_3"],
      truncatedIds: [],
      batches: 1,
      model: "test-model",
    });
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getAllByRole("button", { name: "Related issues" })[0]);

    await waitFor(() =>
      expect(apiMock.qualityRelatedMemories).toHaveBeenCalledWith("mem_1", 20),
    );
    expect(await screen.findByText("Same fact")).toBeInTheDocument();
    expect(screen.getByText("Possible conflict")).toBeInTheDocument();
    expect(screen.getByText("The release train departs Saturday.")).toBeInTheDocument();

    fireEvent.click(screen.getAllByRole("button", { name: "Summarize group" })[0]);
    await waitFor(() =>
      expect(apiMock.memoryAiSummarize).toHaveBeenCalledWith([
        "mem_1",
        "mem_2",
        "mem_3",
      ]),
    );
    expect(
      await screen.findByText("The release train schedule changed."),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/2 summarized, 1 omitted, 0 shortened/),
    ).toBeInTheDocument();
  });

  it("records a supersession instead of deleting the older memory", async () => {
    apiMock.qualitySupersede.mockResolvedValue({
      issueId: issue.id,
      kind: issue.kind,
      memoryIds: issue.memoryIds,
      status: "resolved",
      note: "Superseded by mem_2",
      actor: "desktop",
      createdAt: "2026-01-01T00:00:00Z",
      updatedAt: "2026-01-01T00:00:00Z",
    });
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Mark superseded" }));
    fireEvent.click(screen.getByRole("button", { name: "Record supersession" }));

    await waitFor(() =>
      expect(apiMock.qualitySupersede).toHaveBeenCalledWith(
        issue.id,
        "mem_2",
        "mem_1",
        undefined,
      ),
    );
    expect(apiMock.qualityDecide).not.toHaveBeenCalled();
  });

  it("undoes a supersession only after confirmation", async () => {
    apiMock.qualityUnsupersede.mockResolvedValue({
      from_memory_id: "mem_2",
      to_memory_id: "mem_1",
      link_type: "supersedes",
      created_at: "2026-01-01T00:00:00Z",
    });
    apiMock.qualityScan.mockResolvedValue(
      report({
        issues: [
          {
            ...issue,
            decision: {
              issueId: issue.id,
              kind: issue.kind,
              memoryIds: issue.memoryIds,
              status: "resolved",
              note: "Superseded by mem_2",
              actor: "desktop",
              createdAt: "2026-01-01T00:00:00Z",
              updatedAt: "2026-01-01T00:00:00Z",
            },
          },
        ],
      }),
    );
    renderPanel();
    await screen.findByText(issue.title);

    fireEvent.click(screen.getByRole("button", { name: "Undo supersession" }));
    expect(apiMock.qualityUnsupersede).not.toHaveBeenCalled();
    const buttons = screen.getAllByRole("button", { name: "Undo supersession" });
    fireEvent.click(buttons[buttons.length - 1]);

    await waitFor(() =>
      expect(apiMock.qualityUnsupersede).toHaveBeenCalledWith(issue.id),
    );
  });
});

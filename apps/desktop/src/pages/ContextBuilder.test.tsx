import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import ContextBuilder from "./ContextBuilder";
import { api } from "../api";
import type { AssembledContext, HandoffPackage } from "../types";

vi.mock("../api", () => ({
  api: { assembleContext: vi.fn(), buildHandoff: vi.fn() },
}));

const apiMock = vi.mocked(api);

const assembled: AssembledContext = {
  task: "Summarize deployment",
  profile: "balanced",
  token_budget: 1000,
  tokens_used: 640,
  tokenizer: "heuristic",
  exact_tokens: false,
  sections: [
    {
      label: "Constraints",
      memory_id: "m-1",
      document_id: null,
      content: "Deploy only on Friday.",
      tokens: 120,
      score: 0.8,
      truncated: true,
      channels: ["fts"],
    },
    {
      label: "Decision",
      memory_id: null,
      document_id: "d-1",
      content: "Use SQLite WAL.",
      tokens: 90,
      score: 0.5,
      truncated: false,
      channels: ["graph"],
    },
  ],
  memories_considered: 12,
  memories_included: 2,
  memories_dropped: 10,
  sources_included: 1,
  duplicates_removed: 0,
  progressive_expanded: true,
  graph_expanded: false,
};

const handoff: HandoffPackage = {
  task: "Ship phase 6",
  created_at: "2026-05-02T10:00:00Z",
  goal: "Ship the desktop app",
  constraints: ["No new dependencies"],
  decisions: ["Use Tauri 2"],
  open_questions: ["Which model?"],
  next_steps: ["Write the tests"],
  evidence: [
    {
      memory_id: "m-9",
      kind: "semantic",
      content: "Tauri is the shell",
      score: 0.7,
      source_document_id: null,
    },
  ],
  token_budget: 2000,
  tokens_used: 350,
  omitted_items: 1,
};

beforeEach(() => {
  vi.resetAllMocks();
  apiMock.assembleContext.mockResolvedValue(assembled);
  apiMock.buildHandoff.mockResolvedValue(handoff);
});

describe("ContextBuilder", () => {
  it("assembles context and shows sections with token counts", async () => {
    render(<ContextBuilder />);

    fireEvent.change(screen.getByLabelText("Task"), {
      target: { value: "Summarize deployment" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Assemble context" }));

    expect(await screen.findByText("Constraints")).toBeInTheDocument();
    expect(screen.getByText("Decision")).toBeInTheDocument();
    expect(screen.getByText("640 / 1000 tokens")).toBeInTheDocument();
    expect(screen.getByText("120 tokens")).toBeInTheDocument();
    expect(screen.getByText("truncated")).toBeInTheDocument();
    expect(screen.getByText("Deploy only on Friday.")).toBeInTheDocument();
    expect(apiMock.assembleContext).toHaveBeenCalledWith({
      task: "Summarize deployment",
      profile: "balanced",
      budget: null,
      maxMemories: null,
      includeSources: true,
    });
  });

  it("builds a handoff package on the handoff tab", async () => {
    render(<ContextBuilder />);

    fireEvent.click(screen.getByRole("tab", { name: "Handoff" }));
    fireEvent.change(screen.getByLabelText("Task"), {
      target: { value: "Ship phase 6" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Build handoff" }));

    expect(await screen.findByText("Ship the desktop app")).toBeInTheDocument();
    expect(screen.getByText("No new dependencies")).toBeInTheDocument();
    expect(screen.getByText("Use Tauri 2")).toBeInTheDocument();
    expect(screen.getByText("Which model?")).toBeInTheDocument();
    expect(screen.getByText("Write the tests")).toBeInTheDocument();
    expect(screen.getByText("Tauri is the shell")).toBeInTheDocument();
    expect(screen.getByText("350 / 2000 tokens")).toBeInTheDocument();
    expect(apiMock.buildHandoff).toHaveBeenCalledWith({
      task: "Ship phase 6",
      budget: 2000,
      maxItems: 12,
    });
  });
});

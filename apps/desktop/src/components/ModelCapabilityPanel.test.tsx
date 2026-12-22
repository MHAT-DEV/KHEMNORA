import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ModelCapabilityPanel } from "./ModelCapabilityPanel";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type { CapabilityReport } from "../types";

vi.mock("../api", () => ({
  api: {
    memoryAiStatus: vi.fn(),
    memoryAiCapability: vi.fn(),
    memoryAiCancel: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

const report: CapabilityReport = {
  model: "test.gguf",
  runtime: { compatible: true, detail: "provider resolved" },
  cancelled: false,
  probesRun: 9,
  outcomes: [
    {
      id: "pair-comparison",
      task: "knowledge_comparison",
      language: "english",
      completed: true,
      passed: false,
      placeholderOrEcho: false,
      structured: true,
      languagePreserved: true,
      detail: "unknown pair relation: maybe",
    },
  ],
  tasks: [
    {
      task: "knowledge_comparison",
      level: "task_compatible",
      probes: 1,
      passed: 0,
      notes: ["pair-comparison: unknown pair relation: maybe"],
    },
    {
      task: "summarization",
      level: "quality_evaluated",
      probes: 2,
      passed: 2,
      notes: [],
    },
    {
      task: "embedding",
      level: "runtime_compatible",
      probes: 0,
      passed: 0,
      notes: [],
    },
  ],
  structuredOutput: { probes: 5, passed: 3 },
};

function renderPanel() {
  return render(
    <LanguageProvider>
      <ModelCapabilityPanel />
    </LanguageProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMock.memoryAiStatus.mockResolvedValue({
    available: true,
    provider: "local",
    model: "test.gguf",
    modelPath: null,
    reason: null,
  });
  apiMock.memoryAiCapability.mockResolvedValue(report);
});

describe("ModelCapabilityPanel", () => {
  it("reports structured-output evidence separately from task levels", async () => {
    renderPanel();
    await screen.findByText("test.gguf");

    fireEvent.click(screen.getByRole("button", { name: "Evaluate model" }));

    expect(
      await screen.findByText("Structured output: 3/5 JSON probes passed"),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/can still fail structured JSON tasks/),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByText("Task guidance"));
    expect(
      screen.getByText(/Needs JSON: relation, confidence and evidence/),
    ).toBeInTheDocument();
    expect(
      screen.getByText("It produced output, but no probe passed. Not suitable yet."),
    ).toBeInTheDocument();
  });

  it("disables evaluation when no local model is configured", async () => {
    apiMock.memoryAiStatus.mockResolvedValue({
      available: false,
      provider: "none",
      model: "",
      modelPath: null,
      reason: "no AI provider configured",
    });
    renderPanel();

    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Evaluate model" }),
      ).toBeDisabled(),
    );
    expect(screen.getByText("no AI provider configured")).toBeInTheDocument();
  });
});

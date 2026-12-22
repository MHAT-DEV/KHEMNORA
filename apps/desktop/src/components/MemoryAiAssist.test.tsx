import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryAiAssist } from "./MemoryAiAssist";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type { Memory, MemoryEnrichment, StructuredExtraction } from "../types";

vi.mock("../api", () => ({
  api: {
    memoryAiStatus: vi.fn(),
    memoryAiEnrich: vi.fn(),
    memoryAiSummarize: vi.fn(),
    memoryAiSummarizeText: vi.fn(),
    memoryAiExtract: vi.fn(),
    memoryAiCancel: vi.fn(),
    updateMemory: vi.fn(),
    createMemory: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

const memory: Memory = {
  id: "mem_1",
  kind: "semantic",
  content: "SQLite stores the vault database.",
  abstraction: null,
  cue_anchors: [],
  confidence: 0.6,
  verification: "unverified",
  importance: 0.5,
  valid_from: null,
  valid_to: null,
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
  archived_at: null,
  revision: 3,
  tags: ["storage"],
  metadata: {},
};

const enrichment: MemoryEnrichment = {
  memoryId: memory.id,
  originalContent: memory.content,
  improvedContent: "The vault database is stored in SQLite.",
  summary: "Vault storage uses SQLite.",
  suggestedKind: "semantic",
  suggestedTags: ["sqlite", "storage"],
  entities: [{ name: "SQLite", entityType: "tool" }],
  keyFacts: [
    {
      statement: "SQLite stores the database",
      sourceQuote: "SQLite stores the vault database",
      origin: "source",
    },
    {
      statement: "It is embedded",
      sourceQuote: null,
      origin: "model",
    },
  ],
  missingContext: ["Is the database encrypted?"],
  possibleDuplicates: [],
  model: "test-model",
};

const extraction: StructuredExtraction = {
  summary: "Storage notes",
  keyFacts: [],
  entities: [{ name: "SQLite", entityType: "tool" }],
  concepts: ["storage"],
  relationships: [{ from: "SQLite", to: "storage", relation: "used_for" }],
  suggestedTags: ["sqlite"],
  suggestedMemories: [
    {
      kind: "semantic",
      content: "The vault database is SQLite.",
      confidence: 0.8,
      tags: ["sqlite"],
      cue_anchors: [],
    },
    {
      kind: "procedural",
      content: "Back up the database before upgrading.",
      confidence: 0.7,
      tags: ["backup"],
      cue_anchors: [],
    },
  ],
  model: "test-model",
};

const collectionSummary = {
  summary: "Fresh summary.",
  includedIds: [memory.id],
  omittedIds: [],
  truncatedIds: [],
  batches: 1,
  model: "test-model",
};

function renderAssist() {
  return render(
    <LanguageProvider>
      <MemoryAiAssist memory={memory} />
    </LanguageProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMock.memoryAiStatus.mockResolvedValue({
    available: true,
    provider: "local",
    model: "test.gguf",
    modelPath: "models/test.gguf",
    reason: null,
  });
});

describe("MemoryAiAssist", () => {
  it("discards a late reply from an older request", async () => {
    let resolveEnrich: (value: MemoryEnrichment) => void = () => {};
    apiMock.memoryAiEnrich.mockReturnValue(
      new Promise((resolve) => {
        resolveEnrich = resolve;
      }),
    );
    apiMock.memoryAiSummarize.mockResolvedValue(collectionSummary);
    renderAssist();

    fireEvent.click(screen.getByRole("button", { name: "Improve" }));
    await waitFor(() => expect(apiMock.memoryAiEnrich).toHaveBeenCalled());
    fireEvent.click(screen.getByRole("button", { name: "Summarize" }));
    await screen.findByText("Fresh summary.");

    resolveEnrich(enrichment);
    await waitFor(() => expect(apiMock.memoryAiEnrich).toHaveBeenCalled());
    expect(screen.queryByLabelText("Improved content")).not.toBeInTheDocument();
    expect(screen.getByText("Fresh summary.")).toBeInTheDocument();
  });

  it("applies an enrichment only after review", async () => {
    apiMock.memoryAiEnrich.mockResolvedValue(enrichment);
    apiMock.updateMemory.mockResolvedValue({ ...memory, revision: 4 });
    renderAssist();

    fireEvent.click(screen.getByRole("button", { name: "Improve" }));
    const editor = await screen.findByLabelText("Improved content");
    expect(editor).toHaveValue("The vault database is stored in SQLite.");
    expect(screen.getByText("model interpretation")).toBeInTheDocument();
    expect(screen.getByText("from source")).toBeInTheDocument();
    expect(apiMock.updateMemory).not.toHaveBeenCalled();

    fireEvent.change(editor, { target: { value: "Edited by the user." } });
    fireEvent.click(screen.getByRole("button", { name: "Apply changes" }));

    await waitFor(() => expect(apiMock.updateMemory).toHaveBeenCalledTimes(1));
    const [id, patch] = apiMock.updateMemory.mock.calls[0];
    expect(id).toBe(memory.id);
    expect(patch).toMatchObject({
      content: "Edited by the user.",
      abstraction: "Vault storage uses SQLite.",
      tags: ["storage", "sqlite"],
      note: "AI enrichment (reviewed)",
      expectedRevision: 3,
    });
  });

  it("creates only the selected extracted memories", async () => {
    apiMock.memoryAiExtract.mockResolvedValue(extraction);
    apiMock.createMemory.mockResolvedValue(memory);
    renderAssist();

    fireEvent.click(screen.getByRole("button", { name: "Extract knowledge" }));
    await screen.findByText("Suggested memories");
    const checkboxes = screen.getAllByRole("checkbox");
    expect(checkboxes).toHaveLength(2);
    fireEvent.click(checkboxes[1]);
    fireEvent.click(screen.getByRole("button", { name: "Create selected memories" }));

    await waitFor(() => expect(apiMock.createMemory).toHaveBeenCalledTimes(1));
    expect(apiMock.createMemory.mock.calls[0][0]).toMatchObject({
      content: "The vault database is SQLite.",
      verification: "ai_generated",
    });
  });

  it("explains an unavailable model and calls nothing else", async () => {
    apiMock.memoryAiStatus.mockResolvedValue({
      available: false,
      provider: "none",
      model: "",
      modelPath: null,
      reason: "no generation model is selected",
    });
    renderAssist();

    fireEvent.click(screen.getByRole("button", { name: "Summarize" }));
    expect(await screen.findByText("no generation model is selected")).toBeInTheDocument();
    expect(apiMock.memoryAiSummarize).not.toHaveBeenCalled();
  });
});

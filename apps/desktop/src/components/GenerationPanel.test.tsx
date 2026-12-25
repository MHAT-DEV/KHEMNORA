import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { GenerationPanel } from "./GenerationPanel";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type { GenerationOutcome, GenerationStatus } from "../types";

vi.mock("../api", () => ({
  api: {
    generationStatus: vi.fn(),
    generationSelectModel: vi.fn(),
    generationRun: vi.fn(),
    generationCancel: vi.fn(),
    generationVerify: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

function status(overrides: Partial<GenerationStatus> = {}): GenerationStatus {
  return {
    backend: "khemnora 0.4.8 / llama.cpp / cpu",
    acceleration: "cpu",
    gpuUsable: false,
    backendNote: null,
    modelPath: "models/SmolLM2-135M-Instruct-Q4_K_M.gguf",
    modelInstalled: true,
    runtimeStatus: "inference_verified",
    evidence: null,
    config: {
      model: null,
      model_path: "models/SmolLM2-135M-Instruct-Q4_K_M.gguf",
      max_tokens: 128,
      context_length: 4096,
      temperature: 0.8,
      top_k: 40,
      top_p: 0.95,
      repeat_penalty: 1.1,
      repeat_last_n: 64,
      seed: 1,
      stop: [],
      threads: 0,
      gpu_layers: 0,
      chat_template: true,
    },
    installedModels: ["SmolLM2-135M-Instruct-Q4_K_M.gguf"],
    ...overrides,
  };
}

function outcome(overrides: Partial<GenerationOutcome> = {}): GenerationOutcome {
  return {
    text: "Paris is the capital of France.",
    finish: "end_of_generation",
    prompt_tokens: 17,
    prompt_tokens_dropped: 0,
    generated_tokens: 8,
    context_length: 4096,
    elapsed_ms: 120,
    ...overrides,
  };
}

function renderPanel() {
  return render(
    <LanguageProvider>
      <GenerationPanel />
    </LanguageProvider>,
  );
}

describe("GenerationPanel", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    document.documentElement.lang = "en";
    apiMock.generationStatus.mockResolvedValue(status());
  });

  it("shows the selected model and backend", async () => {
    renderPanel();
    expect(
      await screen.findByText("models/SmolLM2-135M-Instruct-Q4_K_M.gguf"),
    ).toBeDefined();
    expect(screen.getByText("cpu")).toBeDefined();
    expect(screen.getByText("inference_verified")).toBeDefined();
  });

  it("runs a prompt and shows the final outcome", async () => {
    apiMock.generationRun.mockResolvedValue(outcome());
    renderPanel();
    await screen.findByText("models/SmolLM2-135M-Instruct-Q4_K_M.gguf");

    fireEvent.change(screen.getByLabelText("Prompt"), {
      target: { value: "What is the capital of France?" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Generate" }));

    await waitFor(() =>
      expect(screen.getByText("Paris is the capital of France.")).toBeDefined(),
    );
    expect(apiMock.generationRun).toHaveBeenCalledTimes(1);
    expect(
      screen.getByText(/Finished \(end_of_generation\) after 8 tokens/),
    ).toBeDefined();
  });

  it("sends the chosen context length with the request", async () => {
    apiMock.generationRun.mockResolvedValue(outcome());
    renderPanel();
    await screen.findByText("models/SmolLM2-135M-Instruct-Q4_K_M.gguf");

    fireEvent.change(screen.getByLabelText("Prompt"), {
      target: { value: "Hello" },
    });
    fireEvent.change(screen.getByLabelText("Context length (0 = automatic)"), {
      target: { value: "2048" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Generate" }));

    await waitFor(() =>
      expect(apiMock.generationRun).toHaveBeenCalledWith(
        "Hello",
        expect.objectContaining({ context_length: 2048 }),
      ),
    );
  });

  it("shows model selection success beside the selector above the prompt", async () => {
    apiMock.generationSelectModel.mockResolvedValue(
      status({ modelPath: "models/selected.gguf" }),
    );
    renderPanel();
    await screen.findByText("models/SmolLM2-135M-Instruct-Q4_K_M.gguf");

    fireEvent.change(screen.getByLabelText("Model"), {
      target: { value: "SmolLM2-135M-Instruct-Q4_K_M.gguf" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Use model" }));

    const notice = await screen.findByText(
      "SmolLM2-135M-Instruct-Q4_K_M.gguf is now the generation model.",
    );
    const prompt = screen.getByLabelText("Prompt");
    expect(
      notice.compareDocumentPosition(prompt) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("reports a backend failure without losing the prompt", async () => {
    apiMock.generationRun.mockRejectedValue("No generation model is selected.");
    renderPanel();
    await screen.findByText("models/SmolLM2-135M-Instruct-Q4_K_M.gguf");

    fireEvent.change(screen.getByLabelText("Prompt"), {
      target: { value: "Hello" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Generate" }));

    expect(await screen.findByText("No generation model is selected.")).toBeDefined();
    expect((screen.getByLabelText("Prompt") as HTMLTextAreaElement).value).toBe(
      "Hello",
    );
  });
});

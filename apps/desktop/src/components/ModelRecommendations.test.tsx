import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ModelRecommendation } from "../types";
import { ModelRecommendations } from "./ModelRecommendations";

const apiMock = vi.hoisted(() => ({
  modelRecommendations: vi.fn(),
  modelIdentityStatus: vi.fn(),
  modelInstalled: vi.fn(),
  modelConnectIdentity: vi.fn(),
  modelDisconnectIdentity: vi.fn(),
  modelDownload: vi.fn(),
  modelCancelDownload: vi.fn(),
  modelPauseDownload: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const recommendation: ModelRecommendation = {
  feature: "embedding",
  models: [
    {
      model: {
        id: "acme/embed",
        author: "acme",
        description: "Small embedding model",
        pipelineTag: "feature-extraction",
        tags: ["gguf"],
        downloads: 100,
        likes: 1,
        lastModified: null,
        license: "mit",
        gated: false,
        private: false,
        files: [{ name: "model.gguf", size: 1_048_576, sha256: "abc" }],
      },
      compatibility: "verified",
      reason: "GGUF file with a known size and a matching task.",
      estimatedMemoryBytes: 1_310_720,
      fitsMemory: true,
    },
  ],
  hardware: {
    os: "windows",
    arch: "x86_64",
    cpu: "Test CPU",
    cpus: 8,
    totalMemoryBytes: 16 * 1024 ** 3,
    availableMemoryBytes: 12 * 1024 ** 3,
    gpus: [],
    acceleration: "cpu",
    gpuUsable: false,
  },
  installed: [],
  explanation: "These models publish a GGUF file for the local runtime.",
  identity: { connected: false, source: "anonymous" },
};

describe("ModelRecommendations", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.modelRecommendations.mockResolvedValue(recommendation);
    apiMock.modelIdentityStatus.mockResolvedValue({
      connected: false,
      source: "anonymous",
    });
    apiMock.modelInstalled.mockResolvedValue([]);
    apiMock.modelDownload.mockResolvedValue({
      status: "completed",
      path: "C:/vault/models/model.gguf",
      bytes: 1_048_576,
      sha256: "abc",
      integrity: "verified_sha256",
      resumedFrom: 0,
    });
  });

  it("lists compatible models and requires confirmation before downloading", async () => {
    render(<ModelRecommendations open onClose={() => {}} />);
    expect(await screen.findByText("acme/embed")).toBeInTheDocument();
    expect(screen.getByText("Compatible")).toBeInTheDocument();
    expect(screen.getByText(/1\.0 MiB/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    const confirmation = await screen.findByRole("dialog", {
      name: "Download this model?",
    });
    expect(apiMock.modelDownload).not.toHaveBeenCalled();

    fireEvent.click(
      within(confirmation).getByRole("button", { name: "Download" }),
    );
    await waitFor(() =>
      expect(apiMock.modelDownload).toHaveBeenCalledWith(
        "acme/embed",
        "model.gguf",
        "abc",
        true,
      ),
    );
    expect(
      await screen.findByText(/Downloaded and verified/),
    ).toBeInTheDocument();
  });

  it("connects the user's own identity and never shows the token again", async () => {
    apiMock.modelConnectIdentity.mockImplementation(async () => {
      // The backend status changes once the token is stored.
      apiMock.modelIdentityStatus.mockResolvedValue({
        connected: true,
        source: "user",
      });
      return { connected: true, source: "user" };
    });
    render(<ModelRecommendations open onClose={() => {}} />);
    const input = await screen.findByLabelText(/Hugging Face token/);
    fireEvent.change(input, { target: { value: "hf_user_owned_token" } });
    fireEvent.click(screen.getByRole("button", { name: "Connect account" }));

    await waitFor(() =>
      expect(apiMock.modelConnectIdentity).toHaveBeenCalledWith(
        "hf_user_owned_token",
      ),
    );
    expect(
      await screen.findByText("Using your Hugging Face account"),
    ).toBeInTheDocument();
    expect(screen.queryByLabelText(/Hugging Face token/)).toBeNull();
    expect(document.body.textContent).not.toContain("hf_user_owned_token");
  });

  it("shows discovery failures and retries", async () => {
    apiMock.modelRecommendations.mockRejectedValueOnce("cannot reach Hugging Face");
    render(<ModelRecommendations open onClose={() => {}} />);
    expect(
      await screen.findByText("cannot reach Hugging Face"),
    ).toBeInTheDocument();
    apiMock.modelRecommendations.mockResolvedValue(recommendation);
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    expect(await screen.findByText("acme/embed")).toBeInTheDocument();
  });

  it("explains an empty recommendation list instead of pretending", async () => {
    apiMock.modelRecommendations.mockResolvedValue({
      ...recommendation,
      models: [],
      explanation: "No published GGUF model with a matching task was found.",
    });
    render(<ModelRecommendations open onClose={() => {}} />);
    expect(
      await screen.findByText("No compatible model was found right now."),
    ).toBeInTheDocument();
  });
});

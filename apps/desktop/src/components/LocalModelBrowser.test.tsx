import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../api";
import type { LocalModelFile, LocalModelScan } from "../types";
import { LocalModelBrowser } from "./LocalModelBrowser";

vi.mock("../api", () => ({
  api: {
    modelBrowserScan: vi.fn(),
    modelBrowserImport: vi.fn(),
    modelBrowserPick: vi.fn(),
    embeddingConfigure: vi.fn(),
    generationSelectModel: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

function entry(overrides: Partial<LocalModelFile> = {}): LocalModelFile {
  return {
    path: "D:/Models/example.gguf",
    name: "example.gguf",
    directory: "D:/Models",
    sizeBytes: 2 * 1024 * 1024,
    format: "GGUF",
    compatible: true,
    reason: null,
    fingerprint: "print-1",
    duplicate: false,
    duplicateOf: null,
    inManagedDir: false,
    selectedEmbedding: false,
    selectedGeneration: false,
    ...overrides,
  };
}

function scan(entries: LocalModelFile[], directory = "D:/Models"): LocalModelScan {
  return {
    directory,
    managedDirectory: "G:/vaults/khemnora/models",
    entries,
    unsupportedCount: entries.filter((item) => !item.compatible).length,
    truncated: false,
  };
}

describe("LocalModelBrowser", () => {
  beforeEach(() => {
    vi.resetAllMocks();
  });

  it("validates entries and keeps model operation feedback beside the selected model", async () => {
    const managed = entry({
      path: "G:/vaults/khemnora/models/keeper.gguf",
      name: "keeper.gguf",
      directory: "G:/vaults/khemnora/models",
      inManagedDir: true,
      selectedEmbedding: true,
    });
    const duplicate = entry({
      path: "D:/Models/copy.gguf",
      name: "copy.gguf",
      duplicate: true,
      duplicateOf: "keeper.gguf",
    });
    const unsupported = entry({
      path: "D:/Models/weights.onnx",
      name: "weights.onnx",
      format: "ONNX",
      compatible: false,
      reason: "ONNX models are not supported by the KHEMNORA local runtime.",
    });
    apiMock.modelBrowserScan.mockResolvedValue(
      scan([managed, duplicate, unsupported]),
    );
    apiMock.embeddingConfigure.mockResolvedValue({
      memories_scanned: 12,
      fts_updated: 0,
      embeddings_updated: 12,
    });
    const onEmbeddingConfigured = vi.fn();

    render(
      <LocalModelBrowser onEmbeddingConfigured={onEmbeddingConfigured} />,
    );

    expect(await screen.findByText("keeper.gguf")).toBeInTheDocument();
    expect(screen.getByText("G:/vaults/khemnora/models")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /copy\.gguf/ }));
    expect(
      screen.getByText(/duplicates keeper\.gguf/i),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Add to model library" }),
    ).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /weights\.onnx/ }));
    expect(
      screen.getByText("ONNX models are not supported by the KHEMNORA local runtime."),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /keeper\.gguf/ }));
    fireEvent.click(screen.getByRole("button", { name: "Use for embeddings" }));

    await waitFor(() =>
      expect(apiMock.embeddingConfigure).toHaveBeenCalledWith(managed.path),
    );
    expect(onEmbeddingConfigured).toHaveBeenCalledWith({
      memories_scanned: 12,
      fts_updated: 0,
      embeddings_updated: 12,
    });
    expect(
      await screen.findByText(/keeper\.gguf is now the embedding model/),
    ).toBeInTheDocument();
    expect(screen.getByText(/Indexed memories: 12/)).toBeInTheDocument();
  });

  it("browses a picked file, imports it, and reports success inline", async () => {
    const external = entry({
      path: "D:/Downloads/new.gguf",
      name: "new.gguf",
      directory: "D:/Downloads",
      fingerprint: "print-new",
    });
    const imported = entry({
      ...external,
      path: "G:/vaults/khemnora/models/new.gguf",
      directory: "G:/vaults/khemnora/models",
      inManagedDir: true,
    });
    let defaultScans = 0;
    apiMock.modelBrowserScan.mockImplementation(async (directory) => {
      if (directory === "D:\\Downloads") return scan([external], "D:\\Downloads");
      defaultScans += 1;
      return defaultScans === 1
        ? scan([], "G:/vaults/khemnora/models")
        : scan([imported], "G:/vaults/khemnora/models");
    });
    apiMock.modelBrowserPick.mockResolvedValue("D:\\Downloads\\new.gguf");
    apiMock.modelBrowserImport.mockResolvedValue(imported);

    render(<LocalModelBrowser />);
    await screen.findByText(/No model files in this folder/);
    fireEvent.click(screen.getByRole("button", { name: "Browse files…" }));

    expect(await screen.findByRole("button", { name: /new\.gguf/ })).toBeInTheDocument();
    expect(apiMock.modelBrowserPick).toHaveBeenCalledWith("file");
    expect(apiMock.modelBrowserScan).toHaveBeenCalledWith("D:\\Downloads");
    expect(screen.getByText("Not in the model library yet")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Add to model library" }));

    await waitFor(() =>
      expect(apiMock.modelBrowserImport).toHaveBeenCalledWith(external.path),
    );
    expect(
      await screen.findByText(/Added new\.gguf to the model library/),
    ).toBeInTheDocument();
    expect(screen.getAllByText("In the model library").length).toBeGreaterThan(0);
    expect(
      screen.getByRole("button", { name: "Use for generation" }),
    ).toBeInTheDocument();
  });

  it("surfaces folder scan failures next to the controls and recovers", async () => {
    apiMock.modelBrowserScan
      .mockRejectedValueOnce("Folder not found: D:/Missing")
      .mockResolvedValueOnce(scan([entry()]));

    render(<LocalModelBrowser />);
    expect(
      await screen.findByText("Folder not found: D:/Missing"),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Scan again" }));
    expect(await screen.findByText("example.gguf")).toBeInTheDocument();
    expect(
      screen.queryByText("Folder not found: D:/Missing"),
    ).not.toBeInTheDocument();
  });

  it("handles cancelled and unsupported file picks", async () => {
    apiMock.modelBrowserScan.mockResolvedValue(scan([entry()], "D:/Models"));
    apiMock.modelBrowserPick
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce("D:\\Models\\notes.txt");

    render(<LocalModelBrowser />);
    await screen.findByText("example.gguf");

    fireEvent.click(screen.getByRole("button", { name: "Browse files…" }));
    expect(
      await screen.findByText("No file or folder was selected."),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Browse files…" }));
    expect(
      await screen.findByText(/notes\.txt is not a recognized model file/),
    ).toBeInTheDocument();
  });
});

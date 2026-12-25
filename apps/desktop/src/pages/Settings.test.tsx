import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import Settings from "./Settings";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import { ThemeProvider } from "../theme";
import { UpdateProvider, UPDATE_AUTO_KEY } from "../updates";
import type { Stats, UpdateCheck } from "../types";

vi.mock("../api", () => ({
  api: {
    appConfig: vi.fn(),
    vaultInfo: vi.fn(),
    reindex: vi.fn(),
    embeddingInfo: vi.fn(),
    embeddingConfigure: vi.fn(),
    embeddingRebuild: vi.fn(),
    memoryAiStatus: vi.fn(),
    memoryAiCapability: vi.fn(),
    memoryAiCancel: vi.fn(),
    retrievalBenchmark: vi.fn(),
    appVersion: vi.fn(),
    runtimeComponents: vi.fn(),
    migrationStatus: vi.fn(),
    checkUpdate: vi.fn(),
    installUpdate: vi.fn(),
    restartApp: vi.fn(),
    openReleasesPage: vi.fn(),
    modelBrowserScan: vi.fn(),
    modelBrowserImport: vi.fn(),
    modelBrowserPick: vi.fn(),
    generationStatus: vi.fn(),
    generationSelectModel: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

function updateCheck(overrides: Partial<UpdateCheck> = {}): UpdateCheck {
  return {
    currentVersion: "0.1.0",
    channel: "stable",
    available: null,
    latestVersion: null,
    checkedAt: 1_766_000_000,
    cached: false,
    stale: false,
    cacheAgeSeconds: null,
    source: "github-api",
    warning: null,
    diagnostic: null,
    ...overrides,
  };
}

const release020 = {
  version: "0.2.0",
  tag: "v0.2.0",
  name: "KHEMNORA v0.2.0",
  notes: "Faster retrieval and a new graph view.",
  publishedAt: "2026-12-19T00:00:00Z",
  prerelease: false,
  htmlUrl: "https://github.com/MHAT-DEV/KHEMNORA/releases/tag/v0.2.0",
  manifestUrl:
    "https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/latest.json",
};

const stats: Stats = {
  memories_total: 120,
  memories_active: 100,
  memories_archived: 20,
  documents: 8,
  tags: 14,
  revisions: 30,
  audit_entries: 55,
};

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.clear();
  document.documentElement.lang = "en";
  delete document.documentElement.dataset.theme;
  apiMock.appConfig.mockResolvedValue({
    vaultDir: "G:/vaults/khemnora",
    aiConfigured: false,
    aiModel: null,
    embeddingProvider: "auto",
    embeddingModel: "khemnora-hash-v1-256",
    embeddingInstalled: false,
  });
  apiMock.embeddingInfo.mockResolvedValue({
    configuredProvider: "auto",
    configuredModel: "khemnora-hash-v1-256",
    modelPath: null,
    installed: false,
    fallback: null,
    status: {
      provider: "hashing",
      model: "khemnora-hash-v1-256",
      dimensions: 256,
      active_model: "khemnora-hash-v1-256",
      model_changed: false,
      memories: 120,
      embedded: 120,
      pending: 0,
      dirty: 0,
      stored_models: [
        {
          model: "khemnora-hash-v1-256",
          dimensions: 256,
          vectors: 120,
          updated_at: null,
        },
      ],
    },
  });
  apiMock.memoryAiStatus.mockResolvedValue({
    available: false,
    provider: "none",
    model: "",
    modelPath: null,
    reason: "select a local GGUF generation model",
  });
  apiMock.vaultInfo.mockResolvedValue({
    vaultDir: "G:/vaults/khemnora",
    databasePath: "G:/vaults/khemnora/khemnora.db",
    schemaVersion: 5,
    encrypted: true,
    stats,
  });
  apiMock.reindex.mockResolvedValue({
    memories_scanned: 100,
    fts_updated: 100,
    embeddings_updated: 0,
  });
  apiMock.appVersion.mockResolvedValue("0.1.0");
  apiMock.modelBrowserScan.mockResolvedValue({
    directory: "G:/vaults/khemnora/models",
    managedDirectory: "G:/vaults/khemnora/models",
    entries: [],
    unsupportedCount: 0,
    truncated: false,
  });
  apiMock.runtimeComponents.mockResolvedValue({
    generated_at: "2026-01-01T00:00:00.000Z",
    vault: "G:/vaults/khemnora/khemnora.db",
    schema_version: 11,
    latest_schema_version: 11,
    cached: false,
    fingerprint: "test",
    overall: "ready",
    required_missing: [],
    components: [
      {
        id: "vault_database",
        name: "Vault database",
        required: true,
        status: "ready",
        detail: "schema v11 is current",
        action: null,
      },
    ],
  });
  apiMock.migrationStatus.mockResolvedValue({
    current_version: 11,
    latest_version: 11,
    pending: [],
    database_is_newer: false,
    history_gap: false,
  });
});

describe("Settings", () => {
  function renderSettings() {
    return render(
      <ThemeProvider>
        <LanguageProvider>
          <UpdateProvider>
            <Settings />
          </UpdateProvider>
        </LanguageProvider>
      </ThemeProvider>,
    );
  }

  it("shows vault info and triggers a refresh reindex", async () => {
    render(<Settings />);

    expect(await screen.findByText("not configured")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Knowledge storage" }));

    expect(await screen.findByText("G:/vaults/khemnora")).toBeInTheDocument();
    expect(
      screen.getByText("G:/vaults/khemnora/khemnora.db"),
    ).toBeInTheDocument();
    expect(screen.getByText("v5")).toBeInTheDocument();
    expect(await screen.findByText("Runtime health")).toBeInTheDocument();
    expect(screen.getByText("Vault database")).toBeInTheDocument();
    expect(screen.getByText("Changes on this page apply immediately.")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Retrieval & index" }));
    fireEvent.click(await screen.findByRole("button", { name: "Refresh index" }));

    await waitFor(() => expect(apiMock.reindex).toHaveBeenCalledWith(false));
    expect(await screen.findByText(/100 memories scanned/)).toBeInTheDocument();
  });

  it("triggers a full rebuild from the rebuild button", async () => {
    render(<Settings />);
    fireEvent.click(await screen.findByRole("tab", { name: "Retrieval & index" }));
    await screen.findByRole("button", { name: "Rebuild index" });

    fireEvent.click(screen.getByRole("button", { name: "Rebuild index" }));

    await waitFor(() => expect(apiMock.reindex).toHaveBeenCalledWith(true));
  });

  it("keeps notifications in their own settings category", async () => {
    render(<Settings />);
    expect(
      screen.queryByText(/Choose what interrupts you with a toast/),
    ).not.toBeInTheDocument();
    fireEvent.click(
      await screen.findByRole("tab", { name: "Notifications" }),
    );
    expect(
      screen.getByText(/Choose what interrupts you with a toast/),
    ).toBeInTheDocument();
  });

  it("shows the local model library and advanced path fallback in AI models", async () => {
    apiMock.generationStatus.mockResolvedValue({
      backend: "llama.cpp",
      acceleration: "cpu",
      gpuUsable: false,
      backendNote: null,
      modelPath: null,
      modelInstalled: false,
      runtimeStatus: "not_loaded",
      evidence: null,
      config: {
        model: null,
        model_path: null,
        max_tokens: 128,
        context_length: 4096,
        temperature: 0.8,
        top_k: 40,
        top_p: 0.95,
        repeat_penalty: 1.1,
      },
      installedModels: [],
    } as never);
    render(<Settings />);
    fireEvent.click(await screen.findByRole("tab", { name: "AI models" }));

    expect(await screen.findByText("Local model library")).toBeInTheDocument();
    expect(
      screen.getByText("Enter a model file path manually"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("Choose what interrupts you with a toast."),
    ).not.toBeInTheDocument();
    const manualDisclosure = screen
      .getByText("Enter a model file path manually")
      .closest("details");
    expect(manualDisclosure).not.toBeNull();
    expect(manualDisclosure).not.toHaveAttribute("open");
  });

  it("moves between settings categories with keyboard arrows", async () => {
    render(<Settings />);
    const general = await screen.findByRole("tab", { name: "General" });
    general.focus();
    fireEvent.keyDown(general, { key: "ArrowDown" });
    expect(
      screen.getByRole("tab", { name: "Language & appearance" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      "settings-tab-appearance",
    );
  });

  it("switches theme and language immediately", async () => {
    render(
      <ThemeProvider>
        <LanguageProvider>
          <Settings />
        </LanguageProvider>
      </ThemeProvider>,
    );
    fireEvent.click(
      await screen.findByRole("tab", { name: "Language & appearance" }),
    );

    fireEvent.click(screen.getByRole("button", { name: "Dark" }));
    await waitFor(() =>
      expect(document.documentElement.dataset.theme).toBe("dark"),
    );
    expect(window.localStorage.getItem("khemnora.theme")).toBe("dark");

    fireEvent.change(screen.getByLabelText("Language"), {
      target: { value: "th" },
    });
    await waitFor(() => expect(document.documentElement.lang).toBe("th"));
    expect(window.localStorage.getItem("khemnora.language")).toBe("th");
  });

  it("checks the update channel and installs an available release", async () => {
    window.localStorage.setItem(UPDATE_AUTO_KEY, "false");
    apiMock.checkUpdate.mockResolvedValue(
      updateCheck({ available: release020, latestVersion: "0.2.0" }),
    );
    apiMock.installUpdate.mockResolvedValue(undefined);

    render(
      <ThemeProvider>
        <LanguageProvider>
          <UpdateProvider>
            <Settings />
          </UpdateProvider>
        </LanguageProvider>
      </ThemeProvider>,
    );
    fireEvent.click(await screen.findByRole("tab", { name: "Updates" }));

    fireEvent.click(
      screen.getByRole("button", { name: "Check for updates" }),
    );
    expect(
      await screen.findByText("Version 0.2.0 is available."),
    ).toBeInTheDocument();
    expect(
      screen.getByText("Faster retrieval and a new graph view."),
    ).toBeInTheDocument();
    expect(apiMock.installUpdate).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByRole("button", { name: "Download & install" }),
    );
    await waitFor(() =>
      expect(apiMock.installUpdate).toHaveBeenCalledWith(
        "https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/latest.json",
        "0.2.0",
      ),
    );
  });

  it("reports when the app is already up to date", async () => {
    window.localStorage.setItem(UPDATE_AUTO_KEY, "false");
    apiMock.checkUpdate.mockResolvedValue(
      updateCheck({ latestVersion: "0.1.0" }),
    );
    renderSettings();
    fireEvent.click(await screen.findByRole("tab", { name: "Updates" }));

    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

    expect(
      await screen.findByText("You are on the latest version."),
    ).toBeInTheDocument();
  });

  it("shows cached release information when GitHub is unreachable", async () => {
    window.localStorage.setItem(UPDATE_AUTO_KEY, "false");
    apiMock.checkUpdate.mockResolvedValue(
      updateCheck({
        available: release020,
        latestVersion: "0.2.0",
        cached: true,
        stale: true,
        cacheAgeSeconds: 90_000,
        warning: "Cannot reach GitHub: the connection timed out.",
        diagnostic: "connect-timeout: timed out after 30s",
      }),
    );
    renderSettings();
    fireEvent.click(await screen.findByRole("tab", { name: "Updates" }));

    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

    expect(
      await screen.findByText("Showing cached release information"),
    ).toBeInTheDocument();
    expect(screen.getByText("Version 0.2.0 is available.")).toBeInTheDocument();
    expect(
      screen.getByText("The cached information is more than a day old."),
    ).toBeInTheDocument();
    expect(screen.getByText("Technical details")).toBeInTheDocument();
    expect(screen.getByText(/Latest discovered v0\.2\.0/)).toBeInTheDocument();
    // A cached answer is not a failed check banner, and the action is Retry.
    expect(screen.queryByText(/Update check failed/)).toBeNull();
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("opens the GitHub release page", async () => {
    renderSettings();
    fireEvent.click(await screen.findByRole("tab", { name: "Updates" }));
    fireEvent.click(screen.getByRole("button", { name: "Open release page" }));
    await waitFor(() => expect(apiMock.openReleasesPage).toHaveBeenCalled());
  });

  it("surfaces update check failures", async () => {
    window.localStorage.setItem(UPDATE_AUTO_KEY, "false");
    apiMock.checkUpdate.mockRejectedValue("network unavailable");
    renderSettings();
    fireEvent.click(await screen.findByRole("tab", { name: "Updates" }));

    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

    expect(
      await screen.findByText("Update check failed: network unavailable"),
    ).toBeInTheDocument();
  });

  it("checks the selected beta channel and clears stale check state", async () => {
    window.localStorage.setItem(UPDATE_AUTO_KEY, "false");
    apiMock.checkUpdate.mockResolvedValue(
      updateCheck({ latestVersion: "0.1.0" }),
    );
    renderSettings();
    fireEvent.click(await screen.findByRole("tab", { name: "Updates" }));

    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
    await screen.findByText("You are on the latest version.");

    fireEvent.change(screen.getByLabelText("Update channel"), {
      target: { value: "beta" },
    });
    expect(screen.queryByText("You are on the latest version.")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
    await waitFor(() =>
      expect(apiMock.checkUpdate).toHaveBeenCalledWith("beta"),
    );
  });
});

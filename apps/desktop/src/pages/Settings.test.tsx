import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import Settings from "./Settings";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import { ThemeProvider } from "../theme";
import { UpdateProvider, UPDATE_AUTO_KEY } from "../updates";
import type { Stats } from "../types";

vi.mock("../api", () => ({
  api: {
    appConfig: vi.fn(),
    vaultInfo: vi.fn(),
    reindex: vi.fn(),
    embeddingInfo: vi.fn(),
    embeddingConfigure: vi.fn(),
    embeddingRebuild: vi.fn(),
    appVersion: vi.fn(),
    checkUpdate: vi.fn(),
    installUpdate: vi.fn(),
    restartApp: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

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

    fireEvent.click(screen.getByRole("button", { name: "Refresh index" }));

    await waitFor(() => expect(apiMock.reindex).toHaveBeenCalledWith(false));
    expect(await screen.findByText(/100 memories scanned/)).toBeInTheDocument();
  });

  it("triggers a full rebuild from the rebuild button", async () => {
    render(<Settings />);
    fireEvent.click(await screen.findByRole("tab", { name: "Knowledge storage" }));
    await screen.findByText("G:/vaults/khemnora");

    fireEvent.click(screen.getByRole("button", { name: "Rebuild index" }));

    await waitFor(() => expect(apiMock.reindex).toHaveBeenCalledWith(true));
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
    apiMock.checkUpdate.mockResolvedValue({
      currentVersion: "0.1.0",
      channel: "stable",
      available: {
        version: "0.2.0",
        tag: "v0.2.0",
        name: "KHEMNORA v0.2.0",
        notes: "Faster retrieval and a new graph view.",
        publishedAt: "2026-12-19T00:00:00Z",
        prerelease: false,
        htmlUrl: "https://github.com/MHAT-DEV/KHEMNORA/releases/tag/v0.2.0",
        manifestUrl:
          "https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/latest.json",
      },
    });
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
    apiMock.checkUpdate.mockResolvedValue({
      currentVersion: "0.1.0",
      channel: "stable",
      available: null,
    });
    renderSettings();
    fireEvent.click(await screen.findByRole("tab", { name: "Updates" }));

    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

    expect(
      await screen.findByText("You are on the latest version."),
    ).toBeInTheDocument();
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
    apiMock.checkUpdate.mockResolvedValue({
      currentVersion: "0.1.0",
      channel: "stable",
      available: null,
    });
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

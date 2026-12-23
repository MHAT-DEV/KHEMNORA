import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Stats, VaultInfo, VaultLifecycleStatus } from "./types";
import App from "./App";

const apiMock = vi.hoisted(() => ({
  openVault: vi.fn(),
  vaultStatus: vi.fn(),
  vaultInfo: vi.fn(),
  vaultRevision: vi.fn(),
  stats: vi.fn(),
  listAudit: vi.fn(),
  reindex: vi.fn(),
  listMemories: vi.fn(),
  listDocuments: vi.fn(),
  search: vi.fn(),
  runtimeComponents: vi.fn(),
  migrationStatus: vi.fn(),
  checkUpdate: vi.fn(),
  notificationsExpire: vi.fn(),
  notificationsSummary: vi.fn(),
  notificationsList: vi.fn(),
}));

vi.mock("./api", () => ({ api: apiMock }));

const stats: Stats = {
  memories_total: 5,
  memories_active: 4,
  memories_archived: 1,
  documents: 2,
  tags: 3,
  revisions: 1,
  audit_entries: 6,
};

const vault: VaultInfo = {
  vaultDir: "C:\\vaults\\test-vault",
  databasePath: "C:\\vaults\\test-vault\\khemnora.db",
  schemaVersion: 4,
  encrypted: true,
  stats,
};

const lifecycle: VaultLifecycleStatus = {
  vaultDir: vault.vaultDir,
  databasePath: vault.databasePath,
  state: "encrypted",
  databaseExists: true,
  databaseEncrypted: true,
  keyEnvelope: true,
  pendingEnvelope: false,
  auditCheckpoint: true,
  configExists: true,
  active: true,
  detail: null,
};

describe("App", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    apiMock.openVault.mockResolvedValue(vault);
    apiMock.vaultStatus.mockResolvedValue(lifecycle);
    apiMock.vaultInfo.mockResolvedValue(vault);
    apiMock.vaultRevision.mockResolvedValue({
      vault: vault.vaultDir,
      schemaVersion: vault.schemaVersion,
      sequence: 1,
      digest: "v0:a1:m0:d0:e0:c0",
    });
    apiMock.stats.mockResolvedValue(stats);
    apiMock.listAudit.mockResolvedValue([]);
    apiMock.listMemories.mockResolvedValue([]);
    apiMock.listDocuments.mockResolvedValue([]);
    apiMock.runtimeComponents.mockResolvedValue({
      generated_at: "2026-01-01T00:00:00.000Z",
      vault: vault.vaultDir,
      schema_version: 11,
      latest_schema_version: 11,
      cached: false,
      fingerprint: "test",
      overall: "ready",
      required_missing: [],
      components: [],
    });
    apiMock.migrationStatus.mockResolvedValue({
      current_version: 11,
      latest_version: 11,
      pending: [],
      database_is_newer: false,
      history_gap: false,
    });
    apiMock.checkUpdate.mockResolvedValue({
      currentVersion: "0.1.0",
      channel: "stable",
      available: null,
    });
    apiMock.notificationsExpire.mockResolvedValue(0);
    apiMock.notificationsSummary.mockResolvedValue({
      unread: 0,
      importantUnread: 0,
      criticalUnread: 0,
      active: 0,
    });
    apiMock.notificationsList.mockResolvedValue([]);
  });

  it("shows the active vault and switches pages via the sidebar", async () => {
    render(<App />);

    expect(await screen.findByText("test-vault")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Home" })).toBeInTheDocument();

    const nav = screen.getByRole("navigation", { name: "Primary" });
    fireEvent.click(within(nav).getByRole("button", { name: /Search$/ }));

    expect(screen.getByRole("heading", { name: "Search" })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /Search$/ })).toHaveAttribute(
      "aria-current",
      "page",
    );
  });

  it("remembers the active page across restarts", async () => {
    window.localStorage.setItem("khemnora.page", "search");
    const { unmount } = render(<App />);
    expect(
      await screen.findByRole("heading", { name: "Search" }),
    ).toBeInTheDocument();

    const nav = screen.getByRole("navigation", { name: "Primary" });
    fireEvent.click(within(nav).getByRole("button", { name: /Home$/ }));
    expect(window.localStorage.getItem("khemnora.page")).toBe("dashboard");
    unmount();

    // A page that no longer exists falls back to Home.
    window.localStorage.setItem("khemnora.page", "removed-page");
    render(<App />);
    // Wait for the vault to open before asserting the restored page.
    await screen.findByText("test-vault");
    expect(await screen.findByRole("heading", { name: "Home" })).toBeInTheDocument();
  });

  it("collapses the sidebar and remembers the choice", async () => {
    render(<App />);
    await screen.findByText("test-vault");

    fireEvent.click(
      screen.getByRole("button", { name: "Collapse navigation" }),
    );
    expect(
      screen.getByRole("button", { name: "Expand navigation" }),
    ).toHaveAttribute("aria-expanded", "false");
    expect(window.localStorage.getItem("khemnora.sidebar")).toBe("compact");
  });

  it("shows a graceful vault error state", async () => {
    apiMock.vaultStatus.mockRejectedValueOnce("vault not configured");

    render(<App />);

    expect(await screen.findByText("Vault unavailable")).toBeInTheDocument();
    expect(screen.getByText("vault not configured")).toBeInTheDocument();
  });

  it("recovers from a vault error when the user retries", async () => {
    apiMock.vaultStatus.mockRejectedValueOnce("vault not configured");

    render(<App />);
    expect(await screen.findByText("Technical details")).toBeInTheDocument();

    // The retry reopens the vault and restores the normal workspace.
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("test-vault")).toBeInTheDocument();
    expect(screen.queryByText("Technical details")).not.toBeInTheDocument();
  });

  it("shows first-launch setup instead of creating a vault", async () => {
    apiMock.vaultStatus.mockResolvedValueOnce({
      ...lifecycle,
      state: "uninitialized",
      databaseExists: false,
      databaseEncrypted: false,
      keyEnvelope: false,
      auditCheckpoint: false,
      configExists: false,
      active: false,
    });

    render(<App />);

    expect(await screen.findByText("Set up your vault")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Create encrypted vault" }),
    ).toBeInTheDocument();
    expect(apiMock.openVault).not.toHaveBeenCalled();
  });

  it("shows initialization progress while the vault opens", async () => {
    let release: (value: VaultLifecycleStatus) => void = () => {};
    apiMock.vaultStatus.mockReturnValueOnce(
      new Promise<VaultLifecycleStatus>((resolve) => {
        release = resolve;
      }),
    );
    render(<App />);

    expect(await screen.findByText("Open vault")).toBeInTheDocument();
    expect(screen.getByText("Check runtime components")).toBeInTheDocument();
    release(lifecycle);
    await waitFor(() =>
      expect(screen.queryByText("Open vault")).not.toBeInTheDocument(),
    );
  });
});

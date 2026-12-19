import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Stats, VaultInfo } from "./types";
import App from "./App";

const apiMock = vi.hoisted(() => ({
  openVault: vi.fn(),
  vaultInfo: vi.fn(),
  stats: vi.fn(),
  listAudit: vi.fn(),
  reindex: vi.fn(),
  listMemories: vi.fn(),
  listDocuments: vi.fn(),
  search: vi.fn(),
  checkUpdate: vi.fn(),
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
  stats,
};

describe("App", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    apiMock.openVault.mockResolvedValue(vault);
    apiMock.vaultInfo.mockResolvedValue(vault);
    apiMock.stats.mockResolvedValue(stats);
    apiMock.listAudit.mockResolvedValue([]);
    apiMock.listMemories.mockResolvedValue([]);
    apiMock.listDocuments.mockResolvedValue([]);
    apiMock.checkUpdate.mockResolvedValue({
      currentVersion: "0.1.0",
      channel: "stable",
      available: null,
    });
  });

  it("shows the active vault and switches pages via the sidebar", async () => {
    render(<App />);

    expect(await screen.findByText("test-vault")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Dashboard" })).toBeInTheDocument();

    const nav = screen.getByRole("navigation", { name: "Primary" });
    fireEvent.click(within(nav).getByRole("button", { name: /Search$/ }));

    expect(screen.getByRole("heading", { name: "Search" })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /Search$/ })).toHaveAttribute(
      "aria-current",
      "page",
    );
  });

  it("shows a graceful vault error state", async () => {
    apiMock.openVault.mockRejectedValueOnce("vault not configured");
    apiMock.vaultInfo.mockRejectedValueOnce("no vault open");

    render(<App />);

    expect(await screen.findByText("Vault unavailable")).toBeInTheDocument();
    expect(screen.getByText("vault not configured")).toBeInTheDocument();
  });
});

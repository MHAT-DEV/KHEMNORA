import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import Settings from "./Settings";
import { api } from "../api";
import type { Stats } from "../types";

vi.mock("../api", () => ({
  api: { appConfig: vi.fn(), vaultInfo: vi.fn(), reindex: vi.fn() },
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
  apiMock.appConfig.mockResolvedValue({
    vaultDir: "G:/vaults/khemnora",
    aiConfigured: false,
    aiModel: null,
  });
  apiMock.vaultInfo.mockResolvedValue({
    vaultDir: "G:/vaults/khemnora",
    databasePath: "G:/vaults/khemnora/khemnora.db",
    schemaVersion: 5,
    stats,
  });
  apiMock.reindex.mockResolvedValue({
    memories_scanned: 100,
    fts_updated: 100,
    embeddings_updated: 0,
  });
});

describe("Settings", () => {
  it("shows vault info and triggers a refresh reindex", async () => {
    render(<Settings />);

    expect(await screen.findByText("G:/vaults/khemnora")).toBeInTheDocument();
    expect(
      screen.getByText("G:/vaults/khemnora/khemnora.db"),
    ).toBeInTheDocument();
    expect(screen.getByText("v5")).toBeInTheDocument();
    expect(screen.getByText("not configured")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Refresh index" }));

    await waitFor(() => expect(apiMock.reindex).toHaveBeenCalledWith(false));
    expect(await screen.findByText(/100 memories scanned/)).toBeInTheDocument();
  });

  it("triggers a full rebuild from the rebuild button", async () => {
    render(<Settings />);
    await screen.findByText("G:/vaults/khemnora");

    fireEvent.click(screen.getByRole("button", { name: "Rebuild index" }));

    await waitFor(() => expect(apiMock.reindex).toHaveBeenCalledWith(true));
  });
});

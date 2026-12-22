import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { NavigationProvider } from "../components/navigation";
import type { AuditEntry, IndexReport, Stats } from "../types";
import Dashboard from "./Dashboard";

const apiMock = vi.hoisted(() => ({
  stats: vi.fn(),
  listAudit: vi.fn(),
  reindex: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const stats: Stats = {
  memories_total: 10,
  memories_active: 7,
  memories_archived: 3,
  documents: 12,
  tags: 5,
  revisions: 9,
  audit_entries: 21,
};

const auditEntry: AuditEntry = {
  id: 1,
  at: "2026-01-02T03:04:05Z",
  actor: "user",
  action: "memory.created",
  entity_type: "memory",
  entity_id: "mem-abcdef123456",
  detail: null,
};

const indexReport: IndexReport = {
  memories_scanned: 8,
  fts_updated: 6,
  embeddings_updated: 4,
};

describe("Dashboard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.stats.mockResolvedValue(stats);
    apiMock.listAudit.mockResolvedValue([auditEntry]);
    apiMock.reindex.mockResolvedValue(indexReport);
  });

  it("renders vault stats and recent audit entries from the api", async () => {
    render(<Dashboard />);

    expect(await screen.findByText("7")).toBeInTheDocument();
    expect(screen.getByText("Active memories")).toBeInTheDocument();
    expect(screen.getByText("12")).toBeInTheDocument();
    expect(screen.getByText("Documents")).toBeInTheDocument();
    expect(screen.getByText("memory.created")).toBeInTheDocument();
    expect(screen.getByText("user")).toBeInTheDocument();
    // A vault with content does not get the first-run card.
    expect(screen.queryByText("Start your knowledge space")).not.toBeInTheDocument();
  });

  it("offers a first-run path in an empty vault", async () => {
    apiMock.stats.mockResolvedValue({ ...stats, memories_active: 0, documents: 0 });
    apiMock.listAudit.mockResolvedValue([]);
    const navigate = vi.fn();
    render(
      <NavigationProvider value={{ activeId: "dashboard", navigate }}>
        <Dashboard />
      </NavigationProvider>,
    );

    expect(await screen.findByText("Start your knowledge space")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Find memories" }));
    expect(navigate).toHaveBeenCalledWith("knowledge");
    fireEvent.click(screen.getByRole("button", { name: "Run a search" }));
    expect(navigate).toHaveBeenCalledWith("search");
  });

  it("runs a reindex and shows the returned report", async () => {
    render(<Dashboard />);
    await screen.findByText("Active memories");

    fireEvent.click(screen.getByRole("button", { name: "Prepare knowledge" }));

    await waitFor(() => expect(apiMock.reindex).toHaveBeenCalledWith(false));
    expect(await screen.findByText("8")).toBeInTheDocument();
    expect(screen.getByText("Memories scanned")).toBeInTheDocument();
  });
});

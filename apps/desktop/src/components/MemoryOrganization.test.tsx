import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ToastProvider } from "./Toast";
import type { Collection, MembershipView } from "../types";
import { MemoryOrganization } from "./MemoryOrganization";

const apiMock = vi.hoisted(() => ({
  itemMemberships: vi.fn(),
  collections: vi.fn(),
  collectionMemberAdd: vi.fn(),
  collectionMemberRemove: vi.fn(),
  collectionPrimarySet: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const membership: MembershipView = {
  collection_id: "col-1",
  collection_name: "Project Alpha",
  space_id: "space-default",
  space_name: "General",
  item_kind: "memory",
  item_id: "mem-1",
  is_primary: true,
  added_at: "2026-01-02T00:00:00Z",
};

const other: Collection = {
  id: "col-2",
  space_id: "space-default",
  parent_id: null,
  name: "Reading list",
  description: null,
  position: 1,
  archived_at: null,
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
  item_count: 0,
};

function renderSection() {
  return render(
    <ToastProvider>
      <MemoryOrganization itemKind="memory" itemId="mem-1" />
    </ToastProvider>,
  );
}

describe("MemoryOrganization", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.itemMemberships.mockResolvedValue([membership]);
    apiMock.collections.mockResolvedValue([other]);
    apiMock.collectionMemberAdd.mockResolvedValue({
      collection_id: "col-2",
      item_kind: "memory",
      item_id: "mem-1",
      is_primary: false,
      added_at: "2026-01-03T00:00:00Z",
    });
  });

  it("shows where an item lives, including its main location", async () => {
    renderSection();
    expect(await screen.findByText("General")).toBeInTheDocument();
    expect(screen.getByText("Project Alpha")).toBeInTheDocument();
    expect(screen.getByText("Main location")).toBeInTheDocument();
  });

  it("adds a membership from a dialog", async () => {
    renderSection();
    await screen.findByText("Project Alpha");

    fireEvent.click(screen.getByRole("button", { name: "Add to collection" }));
    fireEvent.change(screen.getByLabelText("Collection"), {
      target: { value: "col-2" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));

    await waitFor(() =>
      expect(apiMock.collectionMemberAdd).toHaveBeenCalledWith(
        "col-2",
        "memory",
        "mem-1",
        false,
      ),
    );
  });
});

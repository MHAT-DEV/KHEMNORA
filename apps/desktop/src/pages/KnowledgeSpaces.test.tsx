import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ToastProvider } from "../components/Toast";
import type { Collection, CollectionItems, Space } from "../types";
import KnowledgeSpaces from "./KnowledgeSpaces";

const apiMock = vi.hoisted(() => ({
  spaces: vi.fn(),
  collections: vi.fn(),
  collectionCreate: vi.fn(),
  collectionUpdate: vi.fn(),
  collectionMove: vi.fn(),
  collectionDelete: vi.fn(),
  collectionItems: vi.fn(),
  collectionMemberAdd: vi.fn(),
  collectionMemberRemove: vi.fn(),
  collectionPrimarySet: vi.fn(),
  itemMemberships: vi.fn(),
  tagsUsage: vi.fn(),
  listMemories: vi.fn(),
  getMemory: vi.fn(),
  getDocument: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const space: Space = {
  id: "space-default",
  name: "General",
  description: null,
  position: 0,
  archived_at: null,
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
};

const collection: Collection = {
  id: "col-1",
  space_id: "space-default",
  parent_id: null,
  name: "Project Alpha",
  description: "Everything about Alpha",
  position: 0,
  archived_at: null,
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
  item_count: 1,
};

const items: CollectionItems = {
  total: 1,
  items: [
    {
      item_kind: "memory",
      item_id: "mem-1",
      title: "A fact worth organizing",
      updated_at: "2026-01-02T00:00:00Z",
      archived: false,
      is_primary: false,
      added_at: "2026-01-02T00:00:00Z",
    },
  ],
};

function renderPage() {
  return render(
    <ToastProvider>
      <KnowledgeSpaces />
    </ToastProvider>,
  );
}

async function openCollection() {
  renderPage();
  fireEvent.click(await screen.findByRole("button", { name: /Project Alpha/ }));
  await screen.findByText("A fact worth organizing");
}

describe("KnowledgeSpaces", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.spaces.mockResolvedValue([space]);
    apiMock.collections.mockResolvedValue([collection]);
    apiMock.collectionItems.mockResolvedValue(items);
    apiMock.tagsUsage.mockResolvedValue([]);
    apiMock.itemMemberships.mockResolvedValue([]);
    apiMock.listMemories.mockResolvedValue([
      {
        id: "mem-1",
        kind: "semantic",
        content: "A fact worth organizing",
        abstraction: null,
        cue_anchors: [],
        confidence: 0.8,
        verification: "unverified",
        importance: 0.5,
        valid_from: null,
        valid_to: null,
        created_at: "2026-01-02T00:00:00Z",
        updated_at: "2026-01-02T00:00:00Z",
        archived_at: null,
        revision: 1,
        tags: [],
        metadata: {},
      },
    ]);
    apiMock.collectionCreate.mockResolvedValue({
      ...collection,
      id: "col-2",
      name: "Reading",
    });
    apiMock.collectionMemberAdd.mockResolvedValue({
      collection_id: "col-1",
      item_kind: "memory",
      item_id: "mem-1",
      is_primary: false,
      added_at: "2026-01-02T00:00:00Z",
    });
    apiMock.collectionMemberRemove.mockResolvedValue(true);
    apiMock.collectionPrimarySet.mockResolvedValue(undefined);
  });

  it("renders the space tree and selects the first space", async () => {
    renderPage();
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /General/ })).toHaveAttribute(
        "class",
        expect.stringContaining("active"),
      ),
    );
    expect(screen.getByRole("button", { name: /Project Alpha/ })).toBeInTheDocument();
  });

  it("creates a collection through a dialog", async () => {
    renderPage();
    await screen.findByRole("button", { name: /General/ });

    fireEvent.click(screen.getByRole("button", { name: "New collection" }));
    fireEvent.change(screen.getByLabelText("Collection name"), {
      target: { value: "Reading" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(apiMock.collectionCreate).toHaveBeenCalledWith(
        "space-default",
        null,
        "Reading",
        null,
      ),
    );
  });

  it("removes selected items only after confirmation", async () => {
    await openCollection();

    fireEvent.click(screen.getByRole("checkbox", { name: "Select A fact worth organizing" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove from collection" }));
    expect(apiMock.collectionMemberRemove).not.toHaveBeenCalled();

    const dialog = screen.getByRole("dialog", {
      name: "Remove the selected items?",
    });
    fireEvent.click(
      within(dialog).getByRole("button", { name: "Remove from collection" }),
    );

    await waitFor(() =>
      expect(apiMock.collectionMemberRemove).toHaveBeenCalledWith(
        "col-1",
        "memory",
        "mem-1",
      ),
    );
  });

  it("adds a memory from the library as a primary location", async () => {
    await openCollection();

    fireEvent.click(screen.getByRole("button", { name: "Add knowledge" }));
    fireEvent.click(await screen.findByLabelText("Set as main location"));
    fireEvent.click(screen.getByRole("button", { name: "Add" }));

    await waitFor(() =>
      expect(apiMock.collectionMemberAdd).toHaveBeenCalledWith(
        "col-1",
        "memory",
        "mem-1",
        true,
      ),
    );
  });
});

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Document } from "../types";
import KnowledgeBrowser from "./KnowledgeBrowser";

const apiMock = vi.hoisted(() => ({
  listDocuments: vi.fn(),
  getDocument: vi.fn(),
  addDocument: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const created: Document = {
  id: "doc-abc123456789",
  title: "Architecture notes",
  media_type: "text/plain",
  origin: null,
  content: "SQLite stores memories in a single vault file.",
  content_hash: "abcdef0123456789",
  created_at: "2026-03-01T08:00:00Z",
  updated_at: "2026-03-01T08:00:00Z",
  metadata: null,
};

describe("KnowledgeBrowser", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.listDocuments.mockResolvedValueOnce([]).mockResolvedValue([created]);
    apiMock.getDocument.mockResolvedValue(created);
    apiMock.addDocument.mockResolvedValue(created);
  });

  it("adds a document and opens its full content", async () => {
    render(<KnowledgeBrowser />);
    await screen.findByText("No documents yet");

    fireEvent.click(screen.getByRole("button", { name: "Add document" }));
    fireEvent.change(screen.getByLabelText(/Title/), {
      target: { value: "Architecture notes" },
    });
    fireEvent.change(screen.getByLabelText(/Content/), {
      target: { value: created.content },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add document" }));

    await waitFor(() =>
      expect(apiMock.addDocument).toHaveBeenCalledWith(
        "Architecture notes",
        created.content,
        null,
      ),
    );
    expect(await screen.findByText(created.content, { selector: "pre" })).toBeInTheDocument();
  });
});

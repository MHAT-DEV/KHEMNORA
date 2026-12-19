import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import Timeline from "./Timeline";
import { api } from "../api";
import type { Memory } from "../types";

vi.mock("../api", () => ({ api: { timeline: vi.fn() } }));

const apiMock = vi.mocked(api);

function makeMemory(
  id: string,
  content: string,
  createdAt: string,
  overrides: Partial<Memory> = {},
): Memory {
  return {
    id,
    kind: "episodic",
    content,
    abstraction: null,
    cue_anchors: [],
    confidence: 0.8,
    verification: "verified",
    importance: 0.5,
    valid_from: null,
    valid_to: null,
    created_at: createdAt,
    updated_at: createdAt,
    archived_at: null,
    revision: 1,
    tags: [],
    metadata: null,
    ...overrides,
  };
}

beforeEach(() => {
  vi.resetAllMocks();
  apiMock.timeline.mockResolvedValue([
    makeMemory("m-1", "Older note on day one", "2026-05-01T09:00:00Z"),
    makeMemory("m-2", "Newer note on day one", "2026-05-01T17:00:00Z", {
      kind: "semantic",
      verification: "inference",
    }),
    makeMemory("m-3", "Second day note", "2026-05-02T08:00:00Z"),
  ]);
});

describe("Timeline", () => {
  it("groups memories by date and shows the newest first", async () => {
    render(<Timeline />);

    await screen.findByText("Second day note");

    // Two distinct days -> two groups.
    expect(screen.getAllByTestId("timeline-group")).toHaveLength(2);
    expect(screen.getByText("Older note on day one")).toBeInTheDocument();

    const entries = screen.getAllByTestId("timeline-entry");
    expect(entries).toHaveLength(3);
    expect(entries[0].textContent).toContain("Second day note");

    expect(await screen.findByText("Semantic")).toBeInTheDocument();
    expect(screen.getByText("Inference")).toBeInTheDocument();
  });

  it("reloads with archived memories when the toggle is enabled", async () => {
    render(<Timeline />);
    await waitFor(() => expect(apiMock.timeline).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByLabelText(/include archived/i));

    await waitFor(() =>
      expect(apiMock.timeline).toHaveBeenLastCalledWith({
        limit: 20,
        offset: 0,
        includeArchived: true,
      }),
    );
  });
});

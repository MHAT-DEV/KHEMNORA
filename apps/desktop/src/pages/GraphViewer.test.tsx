import { render, screen, waitFor, within } from "@testing-library/react";
import { fireEvent } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import GraphViewer from "./GraphViewer";
import { api } from "../api";
import type { Entity, Relationship } from "../types";

vi.mock("../api", () => ({
  api: {
    listEntities: vi.fn(),
    resolveEntity: vi.fn(),
    graph: vi.fn(),
    relationships: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

function makeEntity(id: string, name: string, entityType = "concept"): Entity {
  return {
    id,
    name,
    entity_type: entityType,
    description: null,
    aliases: [],
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    metadata: null,
  };
}

const root = makeEntity("e-root", "KHEMNORA", "project");
const child = makeEntity("e-child", "Memory Engine", "system");

function makeRelation(
  id: string,
  from: string,
  to: string,
  relationType: string,
): Relationship {
  return {
    id,
    from_entity_id: from,
    to_entity_id: to,
    relation_type: relationType,
    confidence: 0.9,
    valid_from: null,
    valid_to: null,
    source_memory_id: null,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    metadata: null,
  };
}

const contains = makeRelation("r-1", root.id, child.id, "contains");
const cycle = makeRelation("r-2", child.id, root.id, "part_of");
const dangling = makeRelation("r-3", root.id, "e-missing", "dangling");

beforeEach(() => {
  vi.resetAllMocks();
  apiMock.listEntities.mockResolvedValue([root, child]);
  apiMock.graph.mockResolvedValue({
    root: root.id,
    depth: 2,
    // Duplicate child: the viewer must de-duplicate nodes.
    entities: [root, child, child],
    // Cycle plus an edge to a missing entity: both must be handled.
    relationships: [contains, cycle, dangling],
  });
  apiMock.relationships.mockResolvedValue([contains]);
});

describe("GraphViewer", () => {
  it("renders nodes and edges from the mocked neighborhood", async () => {
    render(<GraphViewer />);

    const svg = await screen.findByRole("img", {
      name: /entity neighborhood graph/i,
    });

    await waitFor(() =>
      expect(within(svg).getByText("KHEMNORA")).toBeInTheDocument(),
    );
    // Duplicate entity entry renders as a single node.
    expect(within(svg).getAllByText("Memory Engine")).toHaveLength(1);
    // Normal edge and the cycle edge both render.
    expect(within(svg).getByText("contains")).toBeInTheDocument();
    expect(within(svg).getByText("part_of")).toBeInTheDocument();
    // Edge to a missing entity is skipped instead of crashing.
    expect(within(svg).queryByText("dangling")).not.toBeInTheDocument();
    // Relationship table shows the selected entity's relation.
    expect(await screen.findByRole("cell", { name: "contains" })).toBeInTheDocument();
  });

  it("resolves an entity and selects it", async () => {
    const resolved = makeEntity("e-new", "Vector Store", "service");
    apiMock.resolveEntity.mockResolvedValue(resolved);
    render(<GraphViewer />);

    await screen.findByRole("img", { name: /entity neighborhood graph/i });

    fireEvent.change(screen.getByLabelText("Name"), {
      target: { value: "Vector Store" },
    });
    fireEvent.change(screen.getByLabelText("Type"), {
      target: { value: "service" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Resolve" }));

    await waitFor(() =>
      expect(apiMock.resolveEntity).toHaveBeenCalledWith(
        "Vector Store",
        "service",
      ),
    );
    await waitFor(() =>
      expect(apiMock.graph).toHaveBeenLastCalledWith("e-new", 2),
    );
  });
});

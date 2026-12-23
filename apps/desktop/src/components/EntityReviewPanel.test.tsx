import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { EntityReviewPanel } from "./EntityReviewPanel";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type {
  ConsolidationPreview,
  ConsolidationProposal,
  Entity,
  EntityCandidate,
  EntityMergeOutcome,
} from "../types";

vi.mock("../api", () => ({
  api: {
    listEntities: vi.fn(),
    entityAliases: vi.fn(),
    resolveEntityCandidates: vi.fn(),
    consolidationProposals: vi.fn(),
    entityMergeHistory: vi.fn(),
    addEntityAlias: vi.fn(),
    removeEntityAlias: vi.fn(),
    previewEntityMerge: vi.fn(),
    proposeEntityMerge: vi.fn(),
    reviewEntityMerge: vi.fn(),
    applyEntityMerge: vi.fn(),
    revertEntityMerge: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

const alpha: Entity = {
  id: "ent_alpha",
  name: "Acme",
  entity_type: "organization",
  description: null,
  aliases: ["ACME Corp"],
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
  metadata: null,
};

const beta: Entity = {
  ...alpha,
  id: "ent_beta",
  name: "Acme Corporation",
  aliases: [],
};

const candidate: EntityCandidate = {
  entity: beta,
  score: 0.95,
  match_kind: "exact_name",
  reasons: ["normalized names are equal"],
};

const preview: ConsolidationPreview = {
  kind: "entity_merge",
  target_id: alpha.id,
  member_ids: [beta.id],
  effects: ["move 0 alias(es)", "repoint 2 memory link(s)"],
  preserved: ["source entity row is kept as a redirect"],
  conflicts: [],
  reversible: true,
};

const proposal: ConsolidationProposal = {
  id: "prop_1",
  kind: "entity_merge",
  target_kind: "entity",
  target_id: alpha.id,
  member_ids: [beta.id],
  rationale: "Same legal entity",
  preview,
  status: "proposed",
  requested_by: "desktop",
  created_at: "2026-01-02T00:00:00Z",
  reviewed_at: null,
  reviewed_by: null,
  applied_at: null,
  reverted_at: null,
};

const approved: ConsolidationProposal = {
  ...proposal,
  status: "approved",
  reviewed_at: "2026-01-03T00:00:00Z",
  reviewed_by: "desktop",
};

const outcome: EntityMergeOutcome = {
  proposal: { ...approved, status: "applied", applied_at: "2026-01-04T00:00:00Z" },
  history_id: "hist_1",
  source_id: beta.id,
  target_id: alpha.id,
  aliases_moved: 1,
  memory_links_moved: 2,
  relationships_moved: 1,
  relationships_deduplicated: 0,
  claims_repointed: 1,
};

function renderPanel() {
  return render(
    <LanguageProvider>
      <EntityReviewPanel />
    </LanguageProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMock.listEntities.mockResolvedValue([alpha, beta]);
  apiMock.entityAliases.mockResolvedValue([
    {
      alias: "ACME Corp",
      normalized: "acme corp",
      kind: "alias",
      language: "en",
      confidence: 0.9,
      source_memory_id: "mem_1",
      created_at: "2026-01-01T00:00:00Z",
    },
  ]);
  apiMock.resolveEntityCandidates.mockResolvedValue([candidate]);
  apiMock.consolidationProposals.mockResolvedValue([]);
  apiMock.entityMergeHistory.mockResolvedValue([]);
  apiMock.addEntityAlias.mockResolvedValue(true);
  apiMock.removeEntityAlias.mockResolvedValue(true);
  apiMock.previewEntityMerge.mockResolvedValue(preview);
  apiMock.proposeEntityMerge.mockResolvedValue(proposal);
  apiMock.reviewEntityMerge.mockResolvedValue(approved);
  apiMock.applyEntityMerge.mockResolvedValue(outcome);
});

describe("EntityReviewPanel", () => {
  it("adds an alias and walks propose, approve and confirmed apply", async () => {
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: "Acme" }));
    expect(await screen.findByText("ACME Corp")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("New alias"), {
      target: { value: "Acme Inc" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add alias" }));
    await waitFor(() =>
      expect(apiMock.addEntityAlias).toHaveBeenCalledWith(
        "ent_alpha",
        "Acme Inc",
        "alias",
        null,
        1,
        null,
      ),
    );

    fireEvent.click(await screen.findByRole("button", { name: "Preview merge" }));
    expect(
      await screen.findByText("Merge Acme Corporation into Acme"),
    ).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Review rationale"), {
      target: { value: "Same legal entity" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create proposal" }));
    await waitFor(() =>
      expect(apiMock.proposeEntityMerge).toHaveBeenCalledWith(
        "ent_beta",
        "ent_alpha",
        "Same legal entity",
      ),
    );

    fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
    await waitFor(() =>
      expect(apiMock.reviewEntityMerge).toHaveBeenCalledWith("prop_1", true),
    );
    fireEvent.click(await screen.findByRole("button", { name: "Apply merge" }));
    const dialog = await screen.findByRole("dialog");
    expect(
      within(dialog).getByText("Apply this entity merge?"),
    ).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Confirm" }));
    await waitFor(() =>
      expect(apiMock.applyEntityMerge).toHaveBeenCalledWith("prop_1", true),
    );
  });

  it("refuses to propose an incompatible merge", async () => {
    apiMock.previewEntityMerge.mockResolvedValue({
      ...preview,
      reversible: false,
      conflicts: ["entity types differ: source is `person`, target is `organization`"],
    });
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: "Acme" }));
    fireEvent.click(await screen.findByRole("button", { name: "Preview merge" }));

    expect(await screen.findByText("Not reversible")).toBeInTheDocument();
    expect(
      screen.getByText(
        "entity types differ: source is `person`, target is `organization`",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create proposal" })).toBeDisabled();
    expect(apiMock.proposeEntityMerge).not.toHaveBeenCalled();
  });

  it("removes an alias only after confirmation", async () => {
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: "Acme" }));
    await screen.findByText("ACME Corp");

    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("Remove this alias?")).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Confirm" }));

    await waitFor(() =>
      expect(apiMock.removeEntityAlias).toHaveBeenCalledWith(
        "ent_alpha",
        "ACME Corp",
        true,
      ),
    );
  });
});

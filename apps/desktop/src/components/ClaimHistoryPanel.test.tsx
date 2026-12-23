import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ClaimHistoryPanel } from "./ClaimHistoryPanel";
import { api } from "../api";
import { LanguageProvider } from "../i18n";
import type { Claim, ClaimRelationCandidate } from "../types";

vi.mock("../api", () => ({
  api: {
    listClaims: vi.fn(),
    claimHistory: vi.fn(),
    claimEvidence: vi.fn(),
    explainClaimConfidence: vi.fn(),
    explainClaimPair: vi.fn(),
    undoClaimSupersession: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

function claim(overrides: Partial<Claim> = {}): Claim {
  return {
    id: "claim_old",
    memory_id: "mem_1",
    subject_entity_id: "ent_1",
    subject_text: "Acme",
    predicate: "headquarters",
    object_text: "Bangkok",
    object_entity_id: null,
    object_number: null,
    object_unit: null,
    polarity: 1,
    scope: {},
    valid: { from: "2020-01-01T00:00:00Z", to: null },
    tx_from: "2020-02-01T00:00:00Z",
    tx_to: "2026-01-01T00:00:00Z",
    confidence: 0.8,
    confidence_basis: {},
    status: "superseded",
    superseded_by: "claim_new",
    content_key: "acme|headquarters|bangkok",
    created_at: "2020-02-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    metadata: {},
    ...overrides,
  };
}

const oldClaim = claim();
const newClaim = claim({
  id: "claim_new",
  object_text: "Chiang Mai",
  status: "asserted",
  superseded_by: null,
  tx_from: "2026-01-01T00:00:00Z",
  tx_to: null,
  content_key: "acme|headquarters|chiang mai",
});

const pair: ClaimRelationCandidate = {
  left: oldClaim,
  right: newClaim,
  relation: "contradicts",
  score: 0.9,
  reasons: ["same subject and predicate", "different object"],
  valid_relation: "uncertain",
  scope_compatible: true,
  unit_compatible: true,
  polarity_compatible: true,
  object_compatible: false,
};

function renderPanel() {
  return render(
    <LanguageProvider>
      <ClaimHistoryPanel />
    </LanguageProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMock.listClaims.mockResolvedValue([oldClaim]);
  apiMock.claimHistory.mockResolvedValue([oldClaim, newClaim]);
  apiMock.claimEvidence.mockResolvedValue([]);
  apiMock.explainClaimConfidence.mockResolvedValue({
    value: 0.8,
    reasons: ["base confidence 0.800"],
    unknowns: ["no independent verification"],
  });
  apiMock.explainClaimPair.mockResolvedValue(pair);
  apiMock.undoClaimSupersession.mockResolvedValue(
    claim({ status: "asserted", superseded_by: null, tx_to: null }),
  );
});

describe("ClaimHistoryPanel", () => {
  it("explains a pair and undoes a supersession only after confirmation", async () => {
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: /Acme/ }));

    expect(await screen.findByText("Supersession history")).toBeInTheDocument();
    expect(await screen.findByText("different object")).toBeInTheDocument();
    expect(apiMock.explainClaimPair).toHaveBeenCalledWith("claim_old", "claim_new");

    fireEvent.click(screen.getByRole("button", { name: "Undo supersession" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.change(
      within(dialog).getByLabelText("Reason (recorded in the audit log)"),
      { target: { value: "Corrected address" } },
    );
    fireEvent.click(
      within(dialog).getByRole("button", { name: "Undo supersession" }),
    );

    await waitFor(() =>
      expect(apiMock.undoClaimSupersession).toHaveBeenCalledWith(
        "claim_old",
        "Corrected address",
        true,
      ),
    );
    expect(apiMock.listClaims).toHaveBeenLastCalledWith(null, 100);
  });

  it("disables undo for a claim that is not superseded", async () => {
    apiMock.listClaims.mockResolvedValue([newClaim]);
    apiMock.claimHistory.mockResolvedValue([newClaim]);
    renderPanel();

    fireEvent.click(await screen.findByRole("button", { name: /Acme/ }));

    expect(
      await screen.findByRole("button", { name: "Undo supersession" }),
    ).toBeDisabled();
    expect(
      screen.getByText(
        "Only a superseded claim with a recorded replacement can be undone.",
      ),
    ).toBeInTheDocument();
  });

  it("blocks undo when the replacement is no longer current", async () => {
    const laterChange = claim({
      id: "claim_new",
      status: "superseded",
      superseded_by: "claim_later",
      tx_to: "2026-02-01T00:00:00Z",
    });
    apiMock.claimHistory.mockResolvedValue([oldClaim, laterChange]);
    renderPanel();

    fireEvent.click(await screen.findByRole("button", { name: /Acme/ }));

    expect(
      await screen.findByRole("button", { name: "Undo supersession" }),
    ).toBeDisabled();
    expect(
      await screen.findByText(
        "The replacement is no longer current. Undo its later correction first.",
      ),
    ).toBeInTheDocument();
    expect(apiMock.undoClaimSupersession).not.toHaveBeenCalled();
  });

  it("shows an explicit empty state and never invents history", async () => {
    apiMock.listClaims.mockResolvedValue([]);
    renderPanel();

    expect(await screen.findByText("No claims match this filter.")).toBeInTheDocument();
    expect(apiMock.claimHistory).not.toHaveBeenCalled();
  });
});

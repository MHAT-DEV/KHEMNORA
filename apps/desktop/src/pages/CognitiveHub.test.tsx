import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AutonomyPolicy,
  CognitiveOverview,
  ContextPackage,
  MaintenanceTask,
  MemoryDecision,
  MemoryIntelligenceReport,
  MemoryLimits,
  MemoryScoreWeights,
  MemoryProposal,
  TaskFeedback,
  WorkingContext,
  WorkingItem,
  WorkingSession,
} from "../types";
import CognitiveHub from "./CognitiveHub";

const apiMock = vi.hoisted(() => ({
  cognitiveOverview: vi.fn(),
  workingSessions: vi.fn(),
  workingSessionCreate: vi.fn(),
  workingSessionClose: vi.fn(),
  workingItems: vi.fn(),
  workingContext: vi.fn(),
  memoryProposals: vi.fn(),
  proposalReview: vi.fn(),
  proposalApply: vi.fn(),
  proposalRevert: vi.fn(),
  proposalHistory: vi.fn(),
  autonomyPolicies: vi.fn(),
  autonomyPolicySet: vi.fn(),
  cognitiveReflect: vi.fn(),
  cognitiveObserve: vi.fn(),
  memoryFeedback: vi.fn(),
  memoryInspect: vi.fn(),
  cognitiveDecisions: vi.fn(),
  cognitiveContextPackage: vi.fn(),
  cognitiveScoreWeights: vi.fn(),
  cognitiveScoreWeightsSet: vi.fn(),
  cognitiveLimits: vi.fn(),
  cognitiveLimitSet: vi.fn(),
  cognitiveLimitDelete: vi.fn(),
  cognitiveFeedbackRecord: vi.fn(),
  cognitiveFeedbackList: vi.fn(),
  cognitiveFeedbackRevert: vi.fn(),
  cognitiveMaintenanceCreate: vi.fn(),
  cognitiveMaintenanceRun: vi.fn(),
  cognitiveMaintenanceList: vi.fn(),
  cognitiveMaintenanceCancel: vi.fn(),
  memoryIntelligence: vi.fn(),
  retrievalLearningSettings: vi.fn(),
  retrievalLearningSetEnabled: vi.fn(),
  retrievalLearningWeights: vi.fn(),
  retrievalLearningHistory: vi.fn(),
  retrievalLearningRevert: vi.fn(),
  retrievalLearningReset: vi.fn(),
  memoryUtilityHistory: vi.fn(),
  memoryEvolutionRun: vi.fn(),
  memoryEvolutionList: vi.fn(),
  memoryEvolutionFindings: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const at = "2026-12-22T10:00:00.000Z";

const policy: AutonomyPolicy = {
  id: "policy-builtin-default",
  scope: { kind: "global", id: "" },
  autonomy: "assisted",
  allowed_kinds: [],
  allowed_operations: [],
  require_approval: ["delete_memory"],
  max_auto_importance: 0.8,
  allow_sensitive: false,
  created_at: at,
  updated_at: at,
};

const overview: CognitiveOverview = {
  memories_by_layer: {
    working: 21,
    episodic: 22,
    semantic: 23,
    procedural: 24,
  },
  working_sessions_active: 11,
  working_items_active: 12,
  proposals_proposed: 13,
  proposals_approved: 14,
  events_pending: 15,
  events_failed: 16,
  reflection_runs: 17,
  memories_with_usage: 18,
  autonomy: policy,
};

const session: WorkingSession = {
  id: "session-active-123456",
  agent_id: "desktop",
  project_id: null,
  goal: "Ship cognitive hub",
  status: "active",
  metadata: {},
  created_at: at,
  updated_at: at,
  expires_at: "2026-12-22T14:00:00.000Z",
};

const item: WorkingItem = {
  id: "item-1",
  session_id: session.id,
  role: "goal",
  memory_id: null,
  content: "Ship cognitive hub",
  content_key: "ship cognitive hub",
  importance: 1,
  pinned: true,
  metadata: {},
  created_at: at,
  updated_at: at,
  expires_at: null,
};

const context: WorkingContext = {
  session,
  items: [
    {
      role: "goal",
      content: "Ship cognitive hub",
      memory_id: null,
      importance: 1,
      pinned: true,
      tokens: 12,
      score: 0.9,
      truncated: false,
    },
  ],
  token_budget: 512,
  tokens_used: 12,
  tokenizer: "heuristic",
  exact_tokens: false,
  omitted: 0,
  expired: 0,
};

const approvedProposal: MemoryProposal = {
  id: "proposal-1",
  kind: "encode",
  target_memory_id: null,
  payload: { memory: { content: "KHEMNORA runs locally" } },
  rationale: "Encode an observed fact for review",
  confidence: 0.8,
  status: "approved",
  requested_by: "agent:desktop",
  idempotency_key: null,
  last_error: null,
  created_at: at,
  reviewed_at: at,
  reviewed_by: "desktop",
  applied_at: null,
  reverted_at: null,
};

const zeroSignals = {
  novelty: 0,
  goal_relevance: 0,
  long_term_usefulness: 0,
  recurrence: 0,
  user_importance: 0,
  source_reliability: 0,
  confidence: 0,
  temporal_freshness: 0,
  retrieval_frequency: 0,
  relationship_density: 0,
  contradiction_risk: 0,
};

const weights: MemoryScoreWeights = {
  ...zeroSignals,
  novelty: 0.16,
  goal_relevance: 0.14,
  long_term_usefulness: 0.12,
  recurrence: 0.06,
  user_importance: 0.1,
  source_reliability: 0.08,
  confidence: 0.08,
  temporal_freshness: 0.07,
  retrieval_frequency: 0.05,
  relationship_density: 0.06,
  contradiction_risk: 0.08,
};

const decision: MemoryDecision = {
  agent_id: "agent-7",
  project_id: null,
  session_id: null,
  content: "The vault keeps embeddings under the model directory",
  decision: "remember",
  layer: "semantic",
  memory_id: "memory-1",
  duplicate_of: "memory-duplicate",
  proposal_id: null,
  conflict_ids: ["memory-conflict"],
  association_ids: [],
  score: {
    score: 0.72,
    signals: zeroSignals,
    weights,
    contributions: [],
    reasons: ["novelty 0.90 x 0.16 = +0.144"],
  },
  policy: {
    action: "execute",
    operation: "create_memory",
    autonomy: "assisted",
    policy_id: policy.id,
    reasons: [],
  },
  importance_delta: 0.1,
  lifecycle: "elevate",
  rationale: "New information is worth remembering",
};

const maintenanceTask: MaintenanceTask = {
  id: "maintenance-1",
  kind: "embedding",
  status: "pending",
  cursor: null,
  processed: 0,
  total: null,
  batch_size: 50,
  max_batches: 10,
  attempts: 0,
  last_error: null,
  payload: {},
  result: { counters: { fts_updated: 3 }, notes: [] },
  created_by: "desktop",
  created_at: at,
  updated_at: at,
  started_at: null,
  finished_at: null,
  cancel_requested_at: null,
};

const contextPackage: ContextPackage = {
  task: "Explain the vault layout",
  goal: "Answer the user",
  session_id: null,
  token_budget: 800,
  tokens_used: 120,
  tokenizer: "heuristic",
  exact_tokens: false,
  working: null,
  items: [
    {
      memory_id: "memory-2",
      layer: "semantic",
      content: "The vault database lives in the vault directory",
      tokens: 12,
      full_tokens: 12,
      truncated: false,
      score: 0.61,
      signals: {
        relevance: 0.6,
        goal: 0.5,
        working: 0,
        semantic: 0.5,
        project: 0,
        temporal: 1,
        graph: 0,
        entity: 0,
        source_reliability: 0.5,
        usage: 0,
        contradiction: 0,
        freshness: 0.9,
        base_score: 0.5,
        adjusted_score: 0.61,
      },
      provenance: ["memory:memory-2"],
      explanation: "strong lexical relevance",
    },
  ],
  omitted: [
    {
      memory_id: "memory-3",
      layer: "episodic",
      score: 0.2,
      reason: "token budget exhausted",
    },
  ],
  expansion: {
    can_expand: true,
    remaining_budget: 120,
    omitted_count: 1,
    suggested_queries: ["past episodes related to vault"],
  },
  lexical_fallback: false,
};

const feedback: TaskFeedback = {
  id: "feedback-1",
  task: "Explain the vault layout",
  agent_id: "agent-7",
  project_id: null,
  useful_memory_ids: ["memory-2"],
  irrelevant_memory_ids: [],
  missing_information: [],
  outdated_memory_ids: ["memory-3"],
  successful_procedure_ids: [],
  failed_procedure_ids: [],
  new_knowledge: ["The vault can be encrypted"],
  self_evaluation: null,
  applied: true,
  learning_applied: true,
  learning_context_key: "task:vault-layout",
  created_at: at,
};

const limits: MemoryLimits = {
  id: "limits-1",
  scope: { kind: "agent", id: "agent-7" },
  max_creations_per_hour: 20,
  max_proposals_per_hour: null,
  max_open_working_sessions: 4,
  max_reflection_proposals: null,
  max_events_per_run: 50,
  max_auto_importance: null,
  protected_kinds: ["semantic"],
  created_at: at,
  updated_at: at,
};

const intelligence: MemoryIntelligenceReport = {
  generated_at: at,
  adaptive: {
    enabled: true,
    learning_rate: 0.15,
    max_multiplier_delta: 0.35,
    min_positive: 2,
    min_negative: 2,
    decay_per_day: 0.02,
    max_contexts: 500,
  },
  progress: {
    enabled: true,
    contexts: 2,
    samples: 6,
    positive_samples: 4,
    negative_samples: 2,
    updates: 6,
    last_updated: at,
  },
  most_useful: [
    {
      memory_id: "memory-2",
      content: "The vault database lives in the vault directory",
      effective_utility: 0.71,
      long_term: 0.67,
      confidence: 0.4,
      retrieval_count: 2,
      explanation: ["2 positive labels"],
    },
  ],
  underused_valuable: [],
  frequently_retrieved_together: [],
  knowledge_gaps: [{ text: "Vault rotation steps", occurrences: 2 }],
  outdated_or_conflicting: [],
  evolution_proposals: [],
  recent_improvements: [
    {
      kind: "retrieval_learning",
      id: 3,
      context: "global",
      reason: "useful label",
      created_at: at,
      reverted_at: null,
    },
  ],
};

describe("CognitiveHub", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.cognitiveOverview.mockResolvedValue(overview);
    apiMock.workingSessions.mockResolvedValue([session]);
    apiMock.memoryProposals.mockResolvedValue([]);
    apiMock.autonomyPolicies.mockResolvedValue([]);
    apiMock.workingItems.mockResolvedValue([item]);
    apiMock.workingContext.mockResolvedValue(context);
    apiMock.proposalApply.mockResolvedValue({
      ...approvedProposal,
      status: "applied",
    });
    apiMock.autonomyPolicySet.mockResolvedValue(policy);
    apiMock.cognitiveDecisions.mockResolvedValue([]);
    apiMock.cognitiveMaintenanceList.mockResolvedValue([]);
    apiMock.cognitiveLimits.mockResolvedValue([]);
    apiMock.cognitiveScoreWeights.mockResolvedValue(weights);
    apiMock.cognitiveFeedbackList.mockResolvedValue([]);
    apiMock.memoryIntelligence.mockResolvedValue(intelligence);
  });

  it("renders the overview counts returned by the api", async () => {
    render(<CognitiveHub />);

    expect(await screen.findByText("21")).toBeInTheDocument();
    expect(screen.getByText("22")).toBeInTheDocument();
    expect(screen.getByText("Working sessions")).toBeInTheDocument();
    expect(screen.getByText("11")).toBeInTheDocument();
    expect(screen.getByText("Pending proposals")).toBeInTheDocument();
    expect(screen.getByText("13")).toBeInTheDocument();
    expect(screen.getAllByText("assisted").length).toBeGreaterThan(0);
    expect(apiMock.cognitiveOverview).toHaveBeenCalledTimes(1);
  });

  it("renders memory intelligence and disables learned ranking", async () => {
    apiMock.retrievalLearningSetEnabled.mockResolvedValue({
      ...intelligence.adaptive,
      enabled: false,
    });
    render(<CognitiveHub />);

    expect(await screen.findByText("Memory Intelligence")).toBeInTheDocument();
    expect(screen.getByText("Most useful memories")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "Disable learned ranking" }),
    );
    await waitFor(() =>
      expect(apiMock.retrievalLearningSetEnabled).toHaveBeenCalledWith(false),
    );
  });

  it("selects a working session and shows its items and assembled context", async () => {
    render(<CognitiveHub />);

    fireEvent.click(
      await screen.findByRole("button", { name: /Ship cognitive hub/ }),
    );

    await waitFor(() =>
      expect(apiMock.workingItems).toHaveBeenCalledWith(session.id),
    );
    expect(apiMock.workingContext).toHaveBeenCalledWith(session.id, 512);
    expect(await screen.findByText("12 of 512 tokens")).toBeInTheDocument();
    expect(screen.getByText("pinned")).toBeInTheDocument();
  });

  it("applies an approved proposal only after confirmation", async () => {
    apiMock.memoryProposals.mockResolvedValue([approvedProposal]);
    render(<CognitiveHub />);

    fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
    expect(apiMock.proposalApply).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() =>
      expect(apiMock.proposalApply).toHaveBeenCalledWith(approvedProposal.id),
    );
  });

  it("saves an autonomy policy from the form", async () => {
    render(<CognitiveHub />);
    await screen.findByText("Only the built-in policy is active.");

    fireEvent.change(screen.getByLabelText("Level"), {
      target: { value: "autonomous" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save policy" }));

    await waitFor(() =>
      expect(apiMock.autonomyPolicySet).toHaveBeenCalledWith({
        scopeKind: "global",
        scopeId: "",
        autonomy: "autonomous",
        allowOperations: [],
        allowKinds: [],
        requireApproval: [],
        maxImportance: null,
        allowSensitive: false,
      }),
    );
    expect(await screen.findByText("Autonomy policy saved.")).toBeInTheDocument();
  });

  it("lists recent memory decisions with layer, policy action and rationale", async () => {
    apiMock.cognitiveDecisions.mockResolvedValue([decision]);
    render(<CognitiveHub />);

    expect(
      await screen.findByText(
        "The vault keeps embeddings under the model directory",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText("remember")).toBeInTheDocument();
    expect(screen.getByText("execute")).toBeInTheDocument();
    expect(screen.getByText("elevate")).toBeInTheDocument();
    expect(
      screen.getByText("New information is worth remembering"),
    ).toBeInTheDocument();
    expect(screen.getByText(/memory-duplicate/)).toBeInTheDocument();
    expect(apiMock.cognitiveDecisions).toHaveBeenCalledWith(null, 25);
  });

  it("creates a maintenance task and runs it", async () => {
    apiMock.cognitiveMaintenanceList.mockResolvedValue([maintenanceTask]);
    apiMock.cognitiveMaintenanceCreate.mockResolvedValue(maintenanceTask);
    apiMock.cognitiveMaintenanceRun.mockResolvedValue({
      task_id: maintenanceTask.id,
      kind: "embedding",
      status: "completed",
      batches: 1,
      processed: 3,
      cancelled: false,
      result: { counters: { fts_updated: 3 } },
    });
    render(<CognitiveHub />);

    fireEvent.click(await screen.findByRole("button", { name: "Create task" }));
    await waitFor(() =>
      expect(apiMock.cognitiveMaintenanceCreate).toHaveBeenCalledWith(
        "embedding",
        50,
        10,
        {},
      ),
    );

    fireEvent.click(screen.getByRole("button", { name: "Run" }));
    await waitFor(() =>
      expect(apiMock.cognitiveMaintenanceRun).toHaveBeenCalledWith(
        maintenanceTask.id,
      ),
    );
    expect(
      await screen.findByText(/Last run: completed/),
    ).toBeInTheDocument();
  });

  it("shows context package omissions and expansion suggestions", async () => {
    apiMock.cognitiveContextPackage.mockResolvedValue(contextPackage);
    render(<CognitiveHub />);

    fireEvent.change(screen.getByLabelText("Task"), {
      target: { value: "Explain the vault layout" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Assemble package" }));

    await waitFor(() =>
      expect(apiMock.cognitiveContextPackage).toHaveBeenCalledWith(
        expect.objectContaining({
          task: "Explain the vault layout",
          tokenBudget: 800,
          maxItems: 8,
        }),
      ),
    );
    expect(await screen.findByText("token budget exhausted")).toBeInTheDocument();
    expect(
      screen.getByText("past episodes related to vault"),
    ).toBeInTheDocument();
    expect(screen.getByText(/120 tokens remaining/)).toBeInTheDocument();
  });

  it("reverts applied feedback only after confirmation", async () => {
    apiMock.cognitiveFeedbackList.mockResolvedValue([feedback]);
    apiMock.cognitiveFeedbackRevert.mockResolvedValue(1);
    render(<CognitiveHub />);

    fireEvent.click(
      await screen.findByRole("button", { name: "Revert feedback" }),
    );
    expect(apiMock.cognitiveFeedbackRevert).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() =>
      expect(apiMock.cognitiveFeedbackRevert).toHaveBeenCalledWith(feedback.id),
    );
    expect(await screen.findByText("1 adjustment(s) reverted.")).toBeInTheDocument();
  });

  it("saves protection limits for a scope", async () => {
    apiMock.cognitiveLimitSet.mockResolvedValue(limits);
    render(<CognitiveHub />);

    fireEvent.change(await screen.findByLabelText("Creations / hour"), {
      target: { value: "10" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save limits" }));

    await waitFor(() =>
      expect(apiMock.cognitiveLimitSet).toHaveBeenCalledWith({
        scopeKind: "global",
        scopeId: "",
        maxCreationsPerHour: 10,
        maxProposalsPerHour: null,
        maxOpenWorkingSessions: null,
        maxReflectionProposals: null,
        maxEventsPerRun: null,
        maxAutoImportance: null,
        protectedKinds: [],
      }),
    );
    expect(await screen.findByText("Protection limits saved.")).toBeInTheDocument();
  });
});

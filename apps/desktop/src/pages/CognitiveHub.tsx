import { useCallback, useEffect, useState } from "react";
import type { FormEvent } from "react";
import { api } from "../api";
import type {
  AutonomyLevel,
  AutonomyPolicy,
  CandidateSource,
  CognitiveInspection,
  CognitiveLayer,
  CognitiveOverview,
  ContextPackage,
  FeedbackOutcome,
  LimitScopeKind,
  MaintenanceKind,
  MaintenanceRunReport,
  MaintenanceStatus,
  MaintenanceTask,
  MemoryDecision,
  MemoryIntelligenceReport,
  MemoryLimits,
  MemoryScoreWeights,
  MemoryOperation,
  MemoryProposal,
  MemoryProposalHistoryEntry,
  ObserveOutcome,
  PolicyScopeKind,
  ProposalKind,
  ProposalStatus,
  ReflectionReport,
  TaskFeedback,
  WorkingContext,
  WorkingItem,
  WorkingSession,
} from "../types";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  ErrorBanner,
  Field,
  Loading,
  PageHeader,
} from "../components/ui";
import { ConfirmButton } from "../components/ConfirmButton";
import { DetailList, DetailRow } from "../components/DetailRow";
import { JsonBlock } from "../components/JsonBlock";
import { Notice } from "../components/Notice";
import { ScoreBar } from "../components/ScoreBar";
import { StatCard } from "../components/StatCard";
import { useI18n } from "../i18n";

const LAYERS: CognitiveLayer[] = ["working", "episodic", "semantic", "procedural"];
const OPERATIONS: MemoryOperation[] = [
  "create_working",
  "create_memory",
  "link_memory",
  "update_metadata",
  "update_content",
  "archive_memory",
  "supersede_memory",
  "consolidate_memory",
  "delete_memory",
];
const SOURCES: CandidateSource[] = [
  "user_assertion",
  "agent_observation",
  "tool_result",
  "retrieved_document",
  "inference",
];
const PROPOSAL_STATUSES: ProposalStatus[] = [
  "proposed",
  "approved",
  "rejected",
  "applied",
  "reverted",
  "failed",
];
const PROPOSAL_KINDS: ProposalKind[] = [
  "encode",
  "update",
  "archive",
  "link",
  "consolidate",
  "supersede",
];
const AUTONOMY_LEVELS: AutonomyLevel[] = [
  "observe",
  "assisted",
  "autonomous",
  "restricted",
];
const SCOPE_KINDS: PolicyScopeKind[] = ["global", "agent", "project", "memory"];
const LIMIT_SCOPE_KINDS: LimitScopeKind[] = ["global", "agent", "project"];
const MAINTENANCE_KINDS: MaintenanceKind[] = [
  "embedding",
  "graph_associations",
  "duplicate_scan",
  "episode_consolidation",
  "stale_knowledge",
  "contradiction_scan",
  "importance_recalculation",
  "archive_recommendations",
  "retrieval_learning",
  "utility_recalculation",
  "memory_evolution",
  "working_memory_prune",
];
const MAINTENANCE_STATUSES: MaintenanceStatus[] = [
  "pending",
  "running",
  "completed",
  "failed",
  "cancelled",
];
const SCORE_SIGNALS = [
  "novelty",
  "goal_relevance",
  "long_term_usefulness",
  "recurrence",
  "user_importance",
  "source_reliability",
  "confidence",
  "temporal_freshness",
  "retrieval_frequency",
  "relationship_density",
  "contradiction_risk",
] as const;
type ScoreSignal = (typeof SCORE_SIGNALS)[number];
type ScoreDraft = Record<ScoreSignal, string>;

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function parseIds(raw: string): string[] {
  return raw
    .split(/[\s,]+/)
    .map((value) => value.trim())
    .filter(Boolean);
}

function parseOptionalNumber(raw: string): number | null {
  const text = raw.trim();
  if (!text) return null;
  const value = Number(text);
  return Number.isFinite(value) ? value : null;
}

function signalTone(decision: MemoryDecision): "good" | "bad" | "warn" | "info" | "neutral" {
  switch (decision.decision) {
    case "remember":
      return "good";
    case "conflict":
      return "bad";
    case "ignore":
      return "neutral";
    default:
      return "info";
  }
}

function maintenanceTone(
  status: MaintenanceStatus,
): "good" | "bad" | "warn" | "info" | "neutral" {
  switch (status) {
    case "completed":
      return "good";
    case "failed":
      return "bad";
    case "running":
      return "info";
    case "cancelled":
      return "neutral";
    default:
      return "warn";
  }
}

function packageMarkdown(pkg: ContextPackage): string {
  const lines = [`# Context package: ${pkg.task}`];
  if (pkg.goal) lines.push(`goal: ${pkg.goal}`);
  if (pkg.working) {
    lines.push(
      `## Working memory (${pkg.working.tokens_used}/${pkg.working.token_budget} tokens)`,
    );
    for (const item of pkg.working.items) {
      lines.push(`- ${item.role}: ${item.content}`);
    }
  }
  for (const item of pkg.items) {
    lines.push(
      `## ${item.layer} ${item.memory_id} (score ${item.score.toFixed(3)}${item.truncated ? ", compressed" : ""})`,
    );
    lines.push(item.content);
  }
  if (pkg.omitted.length > 0) {
    lines.push(
      `# Omitted: ${pkg.omitted.length} item(s); expand with: ${pkg.expansion.suggested_queries.join(" | ")}`,
    );
  }
  return lines.join("\n");
}

function shortId(id: string): string {
  return id.length > 12 ? `${id.slice(0, 8)}…` : id;
}

function layerLabel(t: ReturnType<typeof useI18n>["t"], layer: CognitiveLayer): string {
  return t(`memoryKind.${layer}`);
}

// ------------------------------------------------------------------ overview

function OverviewSection({
  overview,
  loading,
  error,
  onRetry,
}: {
  overview: CognitiveOverview | null;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}) {
  const { t } = useI18n();
  return (
    <Card title={t("cognitive.overview")}>
      {loading ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={onRetry}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {overview ? (
        <>
          <div className="grid grid-auto">
            {LAYERS.map((layer) => (
              <StatCard
                key={layer}
                label={layerLabel(t, layer)}
                value={overview.memories_by_layer[layer] ?? 0}
              />
            ))}
            <StatCard
              label={t("cognitive.workingSessions")}
              value={overview.working_sessions_active}
            />
            <StatCard
              label={t("cognitive.workingItems")}
              value={overview.working_items_active}
            />
            <StatCard
              label={t("cognitive.proposalsPending")}
              value={overview.proposals_proposed}
              tone="warn"
            />
            <StatCard
              label={t("cognitive.proposalsApproved")}
              value={overview.proposals_approved}
              tone="good"
            />
            <StatCard
              label={t("cognitive.eventsPending")}
              value={overview.events_pending}
            />
            <StatCard
              label={t("cognitive.eventsFailed")}
              value={overview.events_failed}
              tone={overview.events_failed > 0 ? "bad" : "default"}
            />
            <StatCard
              label={t("cognitive.reflectionRuns")}
              value={overview.reflection_runs}
            />
          </div>
          <div className="pill-row">
            <span className="muted">{t("cognitive.autonomyResolved")}</span>
            <Badge tone="info">{overview.autonomy.autonomy}</Badge>
            <span className="muted mono">
              {overview.autonomy.scope.kind}
              {overview.autonomy.scope.id ? `:${overview.autonomy.scope.id}` : ""}
            </span>
          </div>
        </>
      ) : null}
      {!loading && !error && !overview ? (
        <EmptyState title={t("common.noResults")} />
      ) : null}
    </Card>
  );
}

// ----------------------------------------------------------- working memory

function WorkingSection({
  sessions,
  sessionsLoading,
  sessionsError,
  includeClosed,
  onIncludeClosedChange,
  onReloadSessions,
  onChanged,
}: {
  sessions: WorkingSession[];
  sessionsLoading: boolean;
  sessionsError: string | null;
  includeClosed: boolean;
  onIncludeClosedChange: (value: boolean) => void;
  onReloadSessions: () => void;
  onChanged: () => void;
}) {
  const { t, dateTime } = useI18n();
  const [goal, setGoal] = useState("");
  const [projectId, setProjectId] = useState("");
  const [ttl, setTtl] = useState("240");
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [items, setItems] = useState<WorkingItem[]>([]);
  const [context, setContext] = useState<WorkingContext | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [budget, setBudget] = useState("512");

  const selected = sessions.find((session) => session.id === selectedId) ?? null;

  function parsedBudget(): number {
    const value = Number(budget);
    return Number.isFinite(value) && value > 0 ? Math.floor(value) : 512;
  }

  async function selectSession(id: string) {
    setSelectedId(id);
    setItems([]);
    setContext(null);
    setDetailError(null);
    setDetailLoading(true);
    try {
      const [itemList, assembled] = await Promise.all([
        api.workingItems(id),
        api.workingContext(id, parsedBudget()),
      ]);
      setItems(itemList);
      setContext(assembled);
    } catch (error) {
      setDetailError(errorText(error));
    } finally {
      setDetailLoading(false);
    }
  }

  async function assemble() {
    if (!selectedId) return;
    setDetailLoading(true);
    setDetailError(null);
    try {
      setContext(await api.workingContext(selectedId, parsedBudget()));
    } catch (error) {
      setDetailError(errorText(error));
    } finally {
      setDetailLoading(false);
    }
  }

  async function create(event: FormEvent) {
    event.preventDefault();
    if (!goal.trim()) return;
    setCreating(true);
    setCreateError(null);
    try {
      const ttlValue = Number(ttl);
      const session = await api.workingSessionCreate(
        goal.trim(),
        projectId.trim() || null,
        Number.isFinite(ttlValue) && ttlValue > 0 ? Math.floor(ttlValue) : null,
      );
      setGoal("");
      onReloadSessions();
      onChanged();
      await selectSession(session.id);
    } catch (error) {
      setCreateError(errorText(error));
    } finally {
      setCreating(false);
    }
  }

  async function close() {
    if (!selectedId) return;
    try {
      await api.workingSessionClose(selectedId);
      onReloadSessions();
      onChanged();
      await selectSession(selectedId);
    } catch (error) {
      setDetailError(errorText(error));
    }
  }

  return (
    <Card title={t("cognitive.working")}>
      <form className="form-grid" onSubmit={create}>
        <Field label={t("cognitive.goal")}>
          <input
            value={goal}
            placeholder={t("cognitive.goalPlaceholder")}
            onChange={(event) => setGoal(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.project")}>
          <input
            value={projectId}
            placeholder={t("cognitive.projectPlaceholder")}
            onChange={(event) => setProjectId(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.ttlMinutes")}>
          <input
            className="number-input"
            type="number"
            min={1}
            value={ttl}
            onChange={(event) => setTtl(event.target.value)}
          />
        </Field>
        <div className="form-row">
          <Button type="submit" disabled={creating || !goal.trim()}>
            {creating ? t("common.creating") : t("cognitive.createSession")}
          </Button>
        </div>
      </form>
      {createError ? <ErrorBanner message={createError} /> : null}

      <div className="section-head">
        <h3 className="section-title">{t("cognitive.sessions")}</h3>
        <label className="check">
          <input
            type="checkbox"
            checked={includeClosed}
            onChange={(event) => onIncludeClosedChange(event.target.checked)}
          />
          {t("cognitive.includeClosed")}
        </label>
      </div>
      {sessionsLoading ? <Loading /> : null}
      {sessionsError ? (
        <div className="stack-tight">
          <ErrorBanner message={sessionsError} />
          <Button variant="ghost" onClick={onReloadSessions}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {!sessionsLoading && !sessionsError && sessions.length === 0 ? (
        <EmptyState title={t("cognitive.noSessions")} />
      ) : null}
      {sessions.length > 0 ? (
        <ul className="list">
          {sessions.map((session) => (
            <li className="list-item" key={session.id}>
              <button
                type="button"
                className="quick-link"
                aria-pressed={session.id === selectedId}
                onClick={() => void selectSession(session.id)}
              >
                <span className="quick-link-title">
                  {session.goal?.trim() || shortId(session.id)}
                </span>
                <span className="quick-link-hint mono-small">
                  <Badge tone={session.status === "active" ? "good" : "neutral"}>
                    {session.status}
                  </Badge>{" "}
                  {session.expires_at
                    ? dateTime(session.expires_at)
                    : t("common.notAvailable")}
                </span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}

      {!selectedId ? (
        <p className="muted">{t("cognitive.selectSession")}</p>
      ) : (
        <div className="detail-stack">
          <div className="pill-row">
            <Badge tone="info">{selected?.status ?? "?"}</Badge>
            <span className="mono-small">{selectedId}</span>
            {selected?.status === "active" ? (
              <ConfirmButton variant="ghost" onConfirm={() => void close()}>
                {t("cognitive.closeSession")}
              </ConfirmButton>
            ) : null}
          </div>

          {detailLoading ? <Loading /> : null}
          {detailError ? <ErrorBanner message={detailError} /> : null}

          <h4 className="section-title">{t("cognitive.items")}</h4>
          {items.length === 0 && !detailLoading ? (
            <EmptyState title={t("cognitive.noItems")} />
          ) : (
            <ul className="list">
              {items.map((item) => (
                <li className="list-item" key={item.id}>
                  <div className="pill-row">
                    <Badge>{item.role}</Badge>
                    {item.pinned ? <Badge tone="warn">pinned</Badge> : null}
                    <span className="mono-small">{shortId(item.id)}</span>
                  </div>
                  <div>{item.content}</div>
                  <ScoreBar value={item.importance} label={t("common.importance")} />
                </li>
              ))}
            </ul>
          )}

          <h4 className="section-title">{t("cognitive.contextBudget")}</h4>
          <div className="filter-row">
            <Field label={t("cognitive.contextBudget")}>
              <input
                className="number-input"
                type="number"
                min={1}
                value={budget}
                onChange={(event) => setBudget(event.target.value)}
              />
            </Field>
            <div className="form-row">
              <Button variant="ghost" onClick={() => void assemble()}>
                {t("cognitive.assemble")}
              </Button>
            </div>
          </div>
          {context ? (
            <div className="stack-tight">
              <div className="pill-row">
                <Badge tone="info">
                  {t("cognitive.contextUsage", {
                    used: context.tokens_used,
                    budget: context.token_budget,
                  })}
                </Badge>
                <Badge>
                  {t("cognitive.contextOmitted", { count: context.omitted })}
                </Badge>
                <Badge>
                  {t("cognitive.contextExpired", { count: context.expired })}
                </Badge>
                <span className="muted mono-small">
                  {context.tokenizer}
                  {context.exact_tokens ? " · exact" : " · estimated"}
                </span>
              </div>
              {context.items.length === 0 ? (
                <EmptyState title={t("cognitive.contextEmpty")} />
              ) : (
                <ul className="list">
                  {context.items.map((item, index) => (
                    <li className="list-item" key={`${item.role}-${index}`}>
                      <div className="pill-row">
                        <Badge>{item.role}</Badge>
                        <span className="mono-small">
                          {item.tokens} {t("common.tokens")}
                        </span>
                        {item.truncated ? (
                          <Badge tone="warn">{t("common.truncated")}</Badge>
                        ) : null}
                        <ScoreBar value={item.score} label={t("common.score")} />
                      </div>
                      <div>{item.content}</div>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          ) : null}
        </div>
      )}
    </Card>
  );
}

// --------------------------------------------------------------- proposals

function ProposalsSection({ onChanged }: { onChanged: () => void }) {
  const { t, dateTime } = useI18n();
  const [status, setStatus] = useState<ProposalStatus | "">("");
  const [kind, setKind] = useState<ProposalKind | "">("");
  const [proposals, setProposals] = useState<MemoryProposal[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [openHistory, setOpenHistory] = useState<string | null>(null);
  const [history, setHistory] = useState<
    Record<string, MemoryProposalHistoryEntry[]>
  >({});
  const [historyError, setHistoryError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setProposals(await api.memoryProposals(status || null, kind || null, 50));
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, [status, kind]);

  useEffect(() => {
    void load();
  }, [load]);

  async function act(
    id: string,
    action: "approve" | "reject" | "apply" | "revert",
  ) {
    setBusyId(id);
    setActionError(null);
    try {
      if (action === "approve") await api.proposalReview(id, true);
      else if (action === "reject") await api.proposalReview(id, false);
      else if (action === "apply") await api.proposalApply(id);
      else await api.proposalRevert(id);
      await load();
      onChanged();
    } catch (actionFailure) {
      setActionError(errorText(actionFailure));
    } finally {
      setBusyId(null);
    }
  }

  async function toggleHistory(id: string) {
    setHistoryError(null);
    if (openHistory === id) {
      setOpenHistory(null);
      return;
    }
    setOpenHistory(id);
    if (history[id]) return;
    try {
      const entries = await api.proposalHistory(id);
      setHistory((current) => ({ ...current, [id]: entries }));
    } catch (historyFailure) {
      setHistoryError(errorText(historyFailure));
    }
  }

  return (
    <Card title={t("cognitive.proposals")}>
      <div className="filter-row">
        <Field label={t("cognitive.status")}>
          <select
            value={status}
            onChange={(event) =>
              setStatus(event.target.value as ProposalStatus | "")
            }
          >
            <option value="">{t("common.anyStatus")}</option>
            {PROPOSAL_STATUSES.map((value) => (
              <option key={value} value={value}>
                {value}
              </option>
            ))}
          </select>
        </Field>
        <Field label={t("common.kind")}>
          <select
            value={kind}
            onChange={(event) => setKind(event.target.value as ProposalKind | "")}
          >
            <option value="">{t("common.allKinds")}</option>
            {PROPOSAL_KINDS.map((value) => (
              <option key={value} value={value}>
                {value}
              </option>
            ))}
          </select>
        </Field>
        <div className="form-row">
          <Button variant="ghost" onClick={() => void load()} disabled={loading}>
            {t("common.refresh")}
          </Button>
        </div>
      </div>

      {loading ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={() => void load()}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {actionError ? <ErrorBanner message={actionError} /> : null}
      {historyError ? <ErrorBanner message={historyError} /> : null}
      {!loading && !error && proposals.length === 0 ? (
        <EmptyState title={t("cognitive.noProposals")} />
      ) : null}

      <ul className="list">
        {proposals.map((proposal) => (
          <li className="list-item" key={proposal.id}>
            <div className="pill-row">
              <Badge tone="info">{proposal.kind}</Badge>
              <Badge
                tone={
                  proposal.status === "applied"
                    ? "good"
                    : proposal.status === "rejected" ||
                        proposal.status === "failed"
                      ? "bad"
                      : "neutral"
                }
              >
                {proposal.status}
              </Badge>
              <span className="mono-small">{proposal.id}</span>
              <span className="muted small">
                {dateTime(proposal.created_at)}
              </span>
            </div>
            <div>{proposal.rationale}</div>
            <div className="muted small">
              {t("cognitive.requestedBy")}: {proposal.requested_by}
              {proposal.target_memory_id
                ? ` · target ${shortId(proposal.target_memory_id)}`
                : ""}
            </div>
            {proposal.confidence !== null ? (
              <ScoreBar value={proposal.confidence} label={t("common.confidence")} />
            ) : null}
            {proposal.last_error ? (
              <Notice tone="bad">{proposal.last_error}</Notice>
            ) : null}
            <div className="pill-row">
              {proposal.status === "proposed" ? (
                <>
                  <ConfirmButton
                    variant="primary"
                    disabled={busyId === proposal.id}
                    onConfirm={() => void act(proposal.id, "approve")}
                  >
                    {t("cognitive.approve")}
                  </ConfirmButton>
                  <ConfirmButton
                    disabled={busyId === proposal.id}
                    onConfirm={() => void act(proposal.id, "reject")}
                  >
                    {t("cognitive.reject")}
                  </ConfirmButton>
                </>
              ) : null}
              {proposal.status === "approved" ? (
                <ConfirmButton
                  variant="primary"
                  disabled={busyId === proposal.id}
                  onConfirm={() => void act(proposal.id, "apply")}
                >
                  {t("cognitive.apply")}
                </ConfirmButton>
              ) : null}
              {proposal.status === "applied" ? (
                <ConfirmButton
                  disabled={busyId === proposal.id}
                  onConfirm={() => void act(proposal.id, "revert")}
                >
                  {t("cognitive.revert")}
                </ConfirmButton>
              ) : null}
              <Button
                variant="ghost"
                onClick={() => void toggleHistory(proposal.id)}
              >
                {t("cognitive.history")}
              </Button>
            </div>
            {openHistory === proposal.id ? (
              <div className="detail-stack">
                {(history[proposal.id] ?? []).length === 0 ? (
                  <p className="muted">{t("cognitive.noHistory")}</p>
                ) : (
                  (history[proposal.id] ?? []).map((entry) => (
                    <div key={entry.id} className="stack-tight">
                      <div className="pill-row">
                        <Badge>{entry.action}</Badge>
                        <span className="muted small">{entry.actor}</span>
                        <span className="muted small">
                          {dateTime(entry.created_at)}
                        </span>
                      </div>
                      {entry.before !== null ? (
                        <details className="disclosure">
                          <summary>before</summary>
                          <JsonBlock value={entry.before} />
                        </details>
                      ) : null}
                      {entry.after !== null ? (
                        <details className="disclosure">
                          <summary>after</summary>
                          <JsonBlock value={entry.after} />
                        </details>
                      ) : null}
                    </div>
                  ))
                )}
              </div>
            ) : null}
          </li>
        ))}
      </ul>
    </Card>
  );
}

// ---------------------------------------------------------------- autonomy

function CheckGroup<T extends string>({
  legend,
  options,
  selected,
  onToggle,
  label,
}: {
  legend: string;
  options: readonly T[];
  selected: T[];
  onToggle: (value: T) => void;
  label?: (value: T) => string;
}) {
  return (
    <fieldset className="field">
      <legend className="field-label">{legend}</legend>
      <div className="checkbox-row">
        {options.map((option) => (
          <label className="check" key={option}>
            <input
              type="checkbox"
              checked={selected.includes(option)}
              onChange={() => onToggle(option)}
            />
            {label ? label(option) : option}
          </label>
        ))}
      </div>
    </fieldset>
  );
}

function toggle<T>(values: T[], value: T): T[] {
  return values.includes(value)
    ? values.filter((item) => item !== value)
    : [...values, value];
}

function PolicyDetails({ policy }: { policy: AutonomyPolicy }) {
  const { t } = useI18n();
  return (
    <DetailList>
      <DetailRow label={t("cognitive.scope")}>
        <span className="mono">
          {policy.scope.kind}
          {policy.scope.id ? `:${policy.scope.id}` : ""}
        </span>
      </DetailRow>
      <DetailRow label={t("cognitive.level")}>
        <Badge tone="info">{policy.autonomy}</Badge>
      </DetailRow>
      <DetailRow label={t("cognitive.allowKinds")}>
        {policy.allowed_kinds.length === 0
          ? t("common.none")
          : policy.allowed_kinds.map((value) => layerLabel(t, value)).join(", ")}
      </DetailRow>
      <DetailRow label={t("cognitive.allowOperations")}>
        {policy.allowed_operations.length === 0
          ? t("common.none")
          : policy.allowed_operations.join(", ")}
      </DetailRow>
      <DetailRow label={t("cognitive.requireApproval")}>
        {policy.require_approval.length === 0
          ? t("common.none")
          : policy.require_approval.join(", ")}
      </DetailRow>
      <DetailRow label={t("cognitive.maxImportance")}>
        {policy.max_auto_importance ?? t("common.notAvailable")}
      </DetailRow>
      <DetailRow label={t("cognitive.allowSensitive")}>
        {policy.allow_sensitive ? "yes" : "no"}
      </DetailRow>
      <DetailRow label={t("common.updated")}>
        {policy.updated_at}
      </DetailRow>
    </DetailList>
  );
}

function AutonomySection({
  resolved,
  onChanged,
}: {
  resolved: AutonomyPolicy | null;
  onChanged: () => void;
}) {
  const { t } = useI18n();
  const [policies, setPolicies] = useState<AutonomyPolicy[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [scopeKind, setScopeKind] = useState<PolicyScopeKind>("global");
  const [scopeId, setScopeId] = useState("");
  const [autonomy, setAutonomy] = useState<AutonomyLevel>("assisted");
  const [allowOperations, setAllowOperations] = useState<MemoryOperation[]>([]);
  const [allowKinds, setAllowKinds] = useState<CognitiveLayer[]>([]);
  const [requireApproval, setRequireApproval] = useState<MemoryOperation[]>([]);
  const [maxImportance, setMaxImportance] = useState("");
  const [allowSensitive, setAllowSensitive] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setPolicies(await api.autonomyPolicies());
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const maxText = maxImportance.trim();
  const maxValue = maxText === "" ? null : Number(maxText);
  const maxValid =
    maxValue === null ||
    (Number.isFinite(maxValue) && maxValue >= 0 && maxValue <= 1);
  const scopeValid = scopeKind === "global" || scopeId.trim() !== "";

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!maxValid || !scopeValid) return;
    setSaving(true);
    setSaveError(null);
    setSaved(false);
    try {
      await api.autonomyPolicySet({
        scopeKind,
        scopeId: scopeKind === "global" ? "" : scopeId.trim(),
        autonomy,
        allowOperations,
        allowKinds,
        requireApproval,
        maxImportance: maxValue,
        allowSensitive,
      });
      setSaved(true);
      await load();
      onChanged();
    } catch (saveFailure) {
      setSaveError(errorText(saveFailure));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Card title={t("cognitive.autonomy")}>
      {resolved ? (
        <>
          <h3 className="section-title">{t("cognitive.autonomyResolved")}</h3>
          <PolicyDetails policy={resolved} />
        </>
      ) : null}

      <form className="stack" onSubmit={save}>
        <div className="form-grid">
          <Field label={t("cognitive.scope")}>
            <select
              value={scopeKind}
              onChange={(event) =>
                setScopeKind(event.target.value as PolicyScopeKind)
              }
            >
              {SCOPE_KINDS.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("cognitive.scopeId")}>
            <input
              value={scopeId}
              disabled={scopeKind === "global"}
              placeholder={t("cognitive.scopeIdPlaceholder")}
              onChange={(event) => setScopeId(event.target.value)}
            />
          </Field>
          <Field label={t("cognitive.level")}>
            <select
              value={autonomy}
              onChange={(event) =>
                setAutonomy(event.target.value as AutonomyLevel)
              }
            >
              {AUTONOMY_LEVELS.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("cognitive.maxImportance")}>
            <input
              className="number-input"
              type="number"
              min={0}
              max={1}
              step={0.05}
              value={maxImportance}
              placeholder="0.0 – 1.0"
              onChange={(event) => setMaxImportance(event.target.value)}
            />
          </Field>
        </div>
        <CheckGroup
          legend={t("cognitive.allowKinds")}
          options={LAYERS}
          selected={allowKinds}
          onToggle={(value) => setAllowKinds((current) => toggle(current, value))}
          label={(value) => layerLabel(t, value)}
        />
        <CheckGroup
          legend={t("cognitive.allowOperations")}
          options={OPERATIONS}
          selected={allowOperations}
          onToggle={(value) =>
            setAllowOperations((current) => toggle(current, value))
          }
        />
        <CheckGroup
          legend={t("cognitive.requireApproval")}
          options={OPERATIONS}
          selected={requireApproval}
          onToggle={(value) =>
            setRequireApproval((current) => toggle(current, value))
          }
        />
        <label className="check">
          <input
            type="checkbox"
            checked={allowSensitive}
            onChange={(event) => setAllowSensitive(event.target.checked)}
          />
          {t("cognitive.allowSensitive")}
        </label>
        {!maxValid ? <ErrorBanner message={t("cognitive.maxImportanceHint")} /> : null}
        {saveError ? <ErrorBanner message={saveError} /> : null}
        {saved ? <Notice tone="good">{t("cognitive.policySaved")}</Notice> : null}
        <div className="form-row">
          <Button
            type="submit"
            disabled={saving || !maxValid || !scopeValid}
          >
            {saving ? t("common.saving") : t("cognitive.savePolicy")}
          </Button>
        </div>
      </form>

      <h3 className="section-title">{t("cognitive.scopedPolicies")}</h3>
      {loading ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={() => void load()}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {!loading && !error && policies.length === 0 ? (
        <p className="muted">{t("cognitive.noScopedPolicies")}</p>
      ) : null}
      <ul className="list">
        {policies.map((policy) => (
          <li className="list-item" key={policy.id}>
            <div className="pill-row">
              <Badge tone="info">{policy.scope.kind}</Badge>
              <span className="mono-small">
                {policy.scope.id || t("cognitive.scopeKind.global")}
              </span>
              <Badge>{policy.autonomy}</Badge>
            </div>
          </li>
        ))}
      </ul>
    </Card>
  );
}

// -------------------------------------------------------------- reflection

function ReflectionSection({ onChanged }: { onChanged: () => void }) {
  const { t } = useI18n();
  const [scope, setScope] = useState("recent");
  const [propose, setPropose] = useState(false);
  const [report, setReport] = useState<ReflectionReport | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function run(event: FormEvent) {
    event.preventDefault();
    const trimmed = scope.trim();
    if (!trimmed) return;
    setRunning(true);
    setError(null);
    try {
      setReport(await api.cognitiveReflect(trimmed, propose));
      onChanged();
    } catch (runError) {
      setError(errorText(runError));
    } finally {
      setRunning(false);
    }
  }

  return (
    <Card title={t("cognitive.reflection")}>
      <form className="filter-row" onSubmit={run}>
        <Field label={t("cognitive.reflectionScope")}>
          <input value={scope} onChange={(event) => setScope(event.target.value)} />
        </Field>
        <label className="check">
          <input
            type="checkbox"
            checked={propose}
            onChange={(event) => setPropose(event.target.checked)}
          />
          {t("cognitive.propose")}
        </label>
        <div className="form-row">
          <Button type="submit" disabled={running || !scope.trim()}>
            {running ? t("common.loading") : t("cognitive.runReflection")}
          </Button>
        </div>
      </form>
      {error ? <ErrorBanner message={error} /> : null}
      {report ? (
        <div className="stack-tight">
          <div className="pill-row">
            <Badge tone={report.status === "completed" ? "good" : "bad"}>
              {report.status}
            </Badge>
            <Badge>
              {t("cognitive.findings")}: {report.findings.length}
            </Badge>
            <Badge tone="warn">
              {t("cognitive.proposalsPrepared")}: {report.proposal_count}
            </Badge>
          </div>
          {report.findings.length === 0 ? (
            <EmptyState title={t("cognitive.noFindings")} />
          ) : (
            <ul className="list">
              {report.findings.map((finding, index) => (
                <li className="list-item" key={`${finding.kind}-${index}`}>
                  <div className="pill-row">
                    <Badge tone="info">{finding.kind}</Badge>
                    <ScoreBar value={finding.score} label={t("common.score")} />
                  </div>
                  <div>{finding.summary}</div>
                  {finding.evidence_ids.length > 0 ? (
                    <div className="muted mono-small">
                      {finding.evidence_ids.map(shortId).join(", ")}
                    </div>
                  ) : null}
                  {finding.proposal_id ? (
                    <div className="mono-small">
                      {finding.proposal_kind}: {finding.proposal_id}
                    </div>
                  ) : null}
                </li>
              ))}
            </ul>
          )}
        </div>
      ) : null}
    </Card>
  );
}

// --------------------------------------------------------------- observation

function ObserveSection({
  sessions,
  onChanged,
}: {
  sessions: WorkingSession[];
  onChanged: () => void;
}) {
  const { t } = useI18n();
  const [content, setContent] = useState("");
  const [source, setSource] = useState<CandidateSource>("user_assertion");
  const [layer, setLayer] = useState<CognitiveLayer | "">("");
  const [sessionId, setSessionId] = useState("");
  const [projectId, setProjectId] = useState("");
  const [outcome, setOutcome] = useState<ObserveOutcome | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!content.trim()) return;
    setRunning(true);
    setError(null);
    try {
      setOutcome(
        await api.cognitiveObserve(
          content,
          source,
          layer || null,
          sessionId || null,
          projectId.trim() || null,
        ),
      );
      onChanged();
    } catch (submitError) {
      setError(errorText(submitError));
    } finally {
      setRunning(false);
    }
  }

  return (
    <Card title={t("cognitive.observe")}>
      <form className="stack" onSubmit={submit}>
        <Field label={t("cognitive.observation")}>
          <textarea
            value={content}
            placeholder={t("cognitive.observationPlaceholder")}
            onChange={(event) => setContent(event.target.value)}
          />
        </Field>
        <div className="form-grid">
          <Field label={t("cognitive.source")}>
            <select
              value={source}
              onChange={(event) =>
                setSource(event.target.value as CandidateSource)
              }
            >
              {SOURCES.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("cognitive.layer")}>
            <select
              value={layer}
              onChange={(event) =>
                setLayer(event.target.value as CognitiveLayer | "")
              }
            >
              <option value="">{t("common.none")}</option>
              {LAYERS.map((value) => (
                <option key={value} value={value}>
                  {layerLabel(t, value)}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("cognitive.session")}>
            <select
              value={sessionId}
              onChange={(event) => setSessionId(event.target.value)}
            >
              <option value="">{t("common.none")}</option>
              {sessions.map((session) => (
                <option key={session.id} value={session.id}>
                  {session.goal?.trim() || shortId(session.id)}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("cognitive.project")}>
            <input
              value={projectId}
              placeholder={t("cognitive.projectPlaceholder")}
              onChange={(event) => setProjectId(event.target.value)}
            />
          </Field>
        </div>
        <div className="form-row">
          <Button type="submit" disabled={running || !content.trim()}>
            {running ? t("common.loading") : t("cognitive.submitObservation")}
          </Button>
        </div>
      </form>
      {error ? <ErrorBanner message={error} /> : null}
      {outcome ? (
        <div className="detail-stack">
          <Notice tone="info">
            {t("cognitive.observePolicy")}: <strong>{outcome.policy.autonomy}</strong>{" "}
            <span className="mono-small">{outcome.policy.scope.kind}</span>
          </Notice>
          <div className="pill-row">
            <Badge tone="good">
              {t("cognitive.outcomeCreated")}: {outcome.created.length}
            </Badge>
            <Badge>
              {t("cognitive.outcomeExisting")}: {outcome.existing.length}
            </Badge>
            <Badge tone="warn">
              {t("cognitive.outcomeProposals")}: {outcome.proposals.length}
            </Badge>
          </div>
          <ul className="list">
            {outcome.candidates.map((candidate, index) => (
              <li className="list-item" key={`${candidate.decision}-${index}`}>
                <div className="pill-row">
                  <Badge
                    tone={
                      candidate.decision === "created"
                        ? "good"
                        : candidate.decision === "proposed"
                          ? "warn"
                          : candidate.decision === "skipped_low_attention"
                            ? "bad"
                            : "neutral"
                    }
                  >
                    {candidate.decision}
                  </Badge>
                  <Badge tone="info">
                    {layerLabel(t, candidate.classification.layer)}
                  </Badge>
                  <Badge>{candidate.policy.action}</Badge>
                </div>
                <div>{candidate.content}</div>
                <ScoreBar
                  value={candidate.classification.confidence}
                  label={t("common.confidence")}
                />
                <ScoreBar
                  value={candidate.attention.score}
                  label={t("common.importance")}
                />
                {candidate.memory_id ? (
                  <div className="mono-small">memory: {candidate.memory_id}</div>
                ) : null}
                {candidate.proposal_id ? (
                  <div className="mono-small">
                    proposal: {candidate.proposal_id}
                  </div>
                ) : null}
                {candidate.explanation.length > 0 ? (
                  <ul className="muted small">
                    {candidate.explanation.map((line, lineIndex) => (
                      <li key={lineIndex}>{line}</li>
                    ))}
                  </ul>
                ) : null}
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </Card>
  );
}

// ---------------------------------------------------------------- inspection

function InspectSection() {
  const { t, dateTime } = useI18n();
  const [id, setId] = useState("");
  const [inspection, setInspection] = useState<CognitiveInspection | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [feedbackBusy, setFeedbackBusy] = useState(false);
  const [feedback, setFeedback] = useState<number | null>(null);

  async function inspect(event: FormEvent) {
    event.preventDefault();
    if (!id.trim()) return;
    setLoading(true);
    setError(null);
    setInspection(null);
    setFeedback(null);
    try {
      setInspection(await api.memoryInspect(id.trim()));
    } catch (inspectError) {
      setError(errorText(inspectError));
    } finally {
      setLoading(false);
    }
  }

  async function sendFeedback(positive: boolean) {
    if (!inspection) return;
    setFeedbackBusy(true);
    setError(null);
    try {
      setFeedback(await api.memoryFeedback(inspection.memory.id, positive));
    } catch (feedbackError) {
      setError(errorText(feedbackError));
    } finally {
      setFeedbackBusy(false);
    }
  }

  return (
    <Card title={t("cognitive.inspect")}>
      <form className="filter-row" onSubmit={inspect}>
        <Field label={t("cognitive.memoryId")}>
          <input
            value={id}
            placeholder="00000000-0000-0000-0000-000000000000"
            onChange={(event) => setId(event.target.value)}
          />
        </Field>
        <div className="form-row">
          <Button type="submit" disabled={loading || !id.trim()}>
            {loading ? t("common.loading") : t("cognitive.inspectAction")}
          </Button>
        </div>
      </form>
      {error ? <ErrorBanner message={error} /> : null}
      {inspection ? (
        <div className="detail-stack">
          <div className="detail-lead">{inspection.memory.content}</div>
          <div className="pill-row">
            <Badge tone="info">{layerLabel(t, inspection.layer)}</Badge>
            <Badge>{inspection.memory.kind}</Badge>
            <Badge
              tone={inspection.temporal_state === "active" ? "good" : "warn"}
            >
              {inspection.temporal_state}
            </Badge>
            <span className="mono-small">{inspection.memory.id}</span>
          </div>
          <DetailList>
            <DetailRow label={t("common.created")}>
              {dateTime(inspection.memory.created_at)}
            </DetailRow>
            <DetailRow label={t("common.updated")}>
              {dateTime(inspection.memory.updated_at)}
            </DetailRow>
            <DetailRow label={t("common.importance")}>
              <ScoreBar value={inspection.memory.importance} />
            </DetailRow>
            <DetailRow label={t("common.confidence")}>
              <ScoreBar value={inspection.memory.confidence} />
            </DetailRow>
            <DetailRow label={t("cognitive.revisions")}>
              {inspection.revision_count}
            </DetailRow>
            <DetailRow label={t("cognitive.workingReferences")}>
              {inspection.working_references}
            </DetailRow>
            <DetailRow label={t("common.tags")}>
              {inspection.memory.tags.length > 0
                ? inspection.memory.tags.join(", ")
                : t("common.none")}
            </DetailRow>
            <DetailRow label={t("cognitive.temporal")}>
              {inspection.temporal_state}
            </DetailRow>
          </DetailList>

          <div className="pill-row">
            <span className="muted">{t("cognitive.feedback")}</span>
            <Button
              variant="ghost"
              disabled={feedbackBusy}
              onClick={() => void sendFeedback(true)}
            >
              {t("cognitive.helpful")}
            </Button>
            <Button
              variant="ghost"
              disabled={feedbackBusy}
              onClick={() => void sendFeedback(false)}
            >
              {t("cognitive.notHelpful")}
            </Button>
            {feedback !== null ? (
              <Badge tone="good">
                {t("cognitive.utility")}: {feedback.toFixed(2)}
              </Badge>
            ) : null}
          </div>

          <h4 className="section-title">{t("cognitive.usage")}</h4>
          {inspection.usage ? (
            <JsonBlock value={inspection.usage} />
          ) : (
            <p className="muted">{t("common.none")}</p>
          )}

          <h4 className="section-title">{t("cognitive.entities")}</h4>
          {inspection.entities.length === 0 ? (
            <p className="muted">{t("common.none")}</p>
          ) : (
            <ul className="list">
              {inspection.entities.map((entity) => (
                <li className="list-item" key={entity.id}>
                  <Badge>{entity.entity_type}</Badge> {entity.name}
                </li>
              ))}
            </ul>
          )}

          <h4 className="section-title">{t("cognitive.links")}</h4>
          {inspection.links.length === 0 ? (
            <p className="muted">{t("common.none")}</p>
          ) : (
            <ul className="list">
              {inspection.links.map((link, index) => (
                <li className="list-item mono-small" key={index}>
                  {shortId(link.from_memory_id)} → {shortId(link.to_memory_id)}{" "}
                  <Badge>{link.link_type}</Badge>
                </li>
              ))}
            </ul>
          )}

          <h4 className="section-title">{t("cognitive.claims")}</h4>
          {inspection.claims.length === 0 ? (
            <p className="muted">{t("common.none")}</p>
          ) : (
            <ul className="list">
              {inspection.claims.map((claim) => (
                <li className="list-item" key={claim.id}>
                  <span className="mono-small">
                    {claim.subject_text} {claim.predicate} {claim.object_text}
                  </span>{" "}
                  <Badge>{claim.status}</Badge>
                  {claim.confidence !== null ? (
                    <ScoreBar value={claim.confidence} />
                  ) : null}
                </li>
              ))}
            </ul>
          )}

          <h4 className="section-title">{t("cognitive.proposals")}</h4>
          {inspection.proposals.length === 0 ? (
            <p className="muted">{t("common.none")}</p>
          ) : (
            <ul className="list">
              {inspection.proposals.map((proposal) => (
                <li className="list-item" key={proposal.id}>
                  <div className="pill-row">
                    <Badge tone="info">{proposal.kind}</Badge>
                    <Badge>{proposal.status}</Badge>
                  </div>
                  <div>{proposal.rationale}</div>
                </li>
              ))}
            </ul>
          )}

          <h4 className="section-title">{t("common.sources")}</h4>
          {inspection.sources.length === 0 ? (
            <p className="muted">{t("common.none")}</p>
          ) : (
            <ul className="list">
              {inspection.sources.map((source) => (
                <li className="list-item" key={source.id}>
                  <span className="mono-small">
                    {source.document_id ?? t("common.notAvailable")}
                  </span>
                  {source.quote ? <div className="quote">{source.quote}</div> : null}
                </li>
              ))}
            </ul>
          )}
        </div>
      ) : null}
    </Card>
  );
}

// ---------------------------------------------------------- memory activity

function MemoryActivitySection() {
  const { t } = useI18n();
  const [agentId, setAgentId] = useState("");
  const [limit, setLimit] = useState("25");
  const [decisions, setDecisions] = useState<MemoryDecision[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const value = Number(limit);
      setDecisions(
        await api.cognitiveDecisions(
          agentId.trim() || null,
          Number.isFinite(value) && value > 0 ? Math.floor(value) : 25,
        ),
      );
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, [agentId, limit]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <Card title={t("cognitive.memoryActivity")}>
      <div className="filter-row">
        <Field label={t("cognitive.agent")}>
          <input
            value={agentId}
            placeholder={t("cognitive.agentPlaceholder")}
            onChange={(event) => setAgentId(event.target.value)}
          />
        </Field>
        <Field label={t("common.limit")}>
          <input
            className="number-input"
            type="number"
            min={1}
            value={limit}
            onChange={(event) => setLimit(event.target.value)}
          />
        </Field>
        <div className="form-row">
          <Button variant="ghost" onClick={() => void load()} disabled={loading}>
            {t("common.refresh")}
          </Button>
        </div>
      </div>
      {loading ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={() => void load()}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {!loading && !error && decisions.length === 0 ? (
        <EmptyState title={t("cognitive.noDecisions")} />
      ) : null}
      <ul className="list">
        {decisions.map((decision, index) => (
          <li className="list-item" key={`${decision.agent_id}-${index}`}>
            <div className="pill-row">
              <Badge tone={signalTone(decision)}>{decision.decision}</Badge>
              {decision.layer ? (
                <Badge tone="info">{layerLabel(t, decision.layer)}</Badge>
              ) : null}
              {decision.policy ? <Badge>{decision.policy.action}</Badge> : null}
              {decision.lifecycle ? (
                <Badge tone="warn">{decision.lifecycle}</Badge>
              ) : null}
              <span className="mono-small">{decision.agent_id}</span>
            </div>
            <div>{decision.content}</div>
            {decision.score ? (
              <ScoreBar value={decision.score.score} label={t("common.score")} />
            ) : null}
            <div className="muted small">{decision.rationale}</div>
            {decision.duplicate_of ? (
              <div className="mono-small">
                {t("cognitive.duplicateOf")}: {decision.duplicate_of}
              </div>
            ) : null}
            {decision.conflict_ids.length > 0 ? (
              <div className="mono-small">
                {t("cognitive.conflictIds")}:{" "}
                {decision.conflict_ids.map(shortId).join(", ")}
              </div>
            ) : null}
          </li>
        ))}
      </ul>
    </Card>
  );
}

// --------------------------------------------------------------- maintenance

function MaintenanceResult({ result }: { result: unknown }) {
  if (!result || typeof result !== "object" || Array.isArray(result)) return null;
  const record = result as { counters?: unknown; notes?: unknown };
  const entries =
    record.counters && typeof record.counters === "object"
      ? Object.entries(record.counters as Record<string, unknown>).slice(0, 8)
      : [];
  const notes = Array.isArray(record.notes)
    ? record.notes.filter((note): note is string => typeof note === "string").slice(0, 3)
    : [];
  if (entries.length === 0 && notes.length === 0) return null;
  return (
    <div className="stack-tight">
      {entries.length > 0 ? (
        <div className="pill-row">
          {entries.map(([name, value]) => (
            <Badge key={name}>
              {name}: {String(value)}
            </Badge>
          ))}
        </div>
      ) : null}
      {notes.map((note, index) => (
        <div className="muted small" key={index}>
          {note}
        </div>
      ))}
    </div>
  );
}

function MaintenanceSection() {
  const { t, dateTime } = useI18n();
  const [kind, setKind] = useState<MaintenanceKind>("embedding");
  const [batchSize, setBatchSize] = useState("50");
  const [maxBatches, setMaxBatches] = useState("10");
  const [payload, setPayload] = useState("{}");
  const [payloadError, setPayloadError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [status, setStatus] = useState<MaintenanceStatus | "">("");
  const [tasks, setTasks] = useState<MaintenanceTask[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [lastReport, setLastReport] = useState<MaintenanceRunReport | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setTasks(await api.cognitiveMaintenanceList(status || null, 50));
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, [status]);

  useEffect(() => {
    void load();
  }, [load]);

  async function create(event: FormEvent) {
    event.preventDefault();
    let parsed: unknown = {};
    try {
      parsed = payload.trim() ? JSON.parse(payload) : {};
    } catch {
      setPayloadError(t("cognitive.payloadInvalid"));
      return;
    }
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      setPayloadError(t("cognitive.payloadInvalid"));
      return;
    }
    setPayloadError(null);
    setCreating(true);
    setCreateError(null);
    try {
      const batch = Number(batchSize);
      const batches = Number(maxBatches);
      await api.cognitiveMaintenanceCreate(
        kind,
        Number.isFinite(batch) && batch > 0 ? Math.floor(batch) : 50,
        Number.isFinite(batches) && batches > 0 ? Math.floor(batches) : 10,
        parsed,
      );
      await load();
    } catch (createFailure) {
      setCreateError(errorText(createFailure));
    } finally {
      setCreating(false);
    }
  }

  async function run(id: string) {
    setBusyId(id);
    setActionError(null);
    try {
      setLastReport(await api.cognitiveMaintenanceRun(id));
      await load();
    } catch (runError) {
      setActionError(errorText(runError));
    } finally {
      setBusyId(null);
    }
  }

  async function cancel(id: string) {
    setBusyId(id);
    setActionError(null);
    try {
      await api.cognitiveMaintenanceCancel(id);
      await load();
    } catch (cancelError) {
      setActionError(errorText(cancelError));
    } finally {
      setBusyId(null);
    }
  }

  return (
    <Card title={t("cognitive.maintenance")}>
      <form className="form-grid" onSubmit={create}>
        <Field label={t("cognitive.maintenanceKind")}>
          <select
            value={kind}
            onChange={(event) => setKind(event.target.value as MaintenanceKind)}
          >
            {MAINTENANCE_KINDS.map((value) => (
              <option key={value} value={value}>
                {value}
              </option>
            ))}
          </select>
        </Field>
        <Field label={t("cognitive.batchSize")}>
          <input
            className="number-input"
            type="number"
            min={1}
            max={1000}
            value={batchSize}
            onChange={(event) => setBatchSize(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.maxBatches")}>
          <input
            className="number-input"
            type="number"
            min={1}
            max={1000}
            value={maxBatches}
            onChange={(event) => setMaxBatches(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.payload")} hint={t("cognitive.payloadHint")}>
          <textarea
            value={payload}
            onChange={(event) => setPayload(event.target.value)}
          />
        </Field>
        {payloadError ? <ErrorBanner message={payloadError} /> : null}
        {createError ? <ErrorBanner message={createError} /> : null}
        <div className="form-row">
          <Button type="submit" disabled={creating}>
            {creating ? t("common.creating") : t("cognitive.createTask")}
          </Button>
        </div>
      </form>

      <div className="filter-row">
        <Field label={t("cognitive.status")}>
          <select
            value={status}
            onChange={(event) =>
              setStatus(event.target.value as MaintenanceStatus | "")
            }
          >
            <option value="">{t("common.anyStatus")}</option>
            {MAINTENANCE_STATUSES.map((value) => (
              <option key={value} value={value}>
                {value}
              </option>
            ))}
          </select>
        </Field>
        <div className="form-row">
          <Button variant="ghost" onClick={() => void load()} disabled={loading}>
            {t("common.refresh")}
          </Button>
        </div>
      </div>

      {lastReport ? (
        <Notice tone={lastReport.status === "completed" ? "good" : "info"}>
          {t("cognitive.maintenanceReport", {
            status: lastReport.status,
            batches: lastReport.batches,
            processed: lastReport.processed,
          })}
        </Notice>
      ) : null}
      {loading ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={() => void load()}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {actionError ? <ErrorBanner message={actionError} /> : null}
      {!loading && !error && tasks.length === 0 ? (
        <EmptyState title={t("cognitive.noMaintenance")} />
      ) : null}
      <ul className="list">
        {tasks.map((task) => (
          <li className="list-item" key={task.id}>
            <div className="pill-row">
              <Badge tone="info">{task.kind}</Badge>
              <Badge tone={maintenanceTone(task.status)}>{task.status}</Badge>
              <span className="mono-small">{shortId(task.id)}</span>
              <span className="muted small">{dateTime(task.created_at)}</span>
            </div>
            <div className="pill-row">
              <Badge>
                {t("cognitive.processed")}: {task.processed}
                {task.total !== null ? ` / ${task.total}` : ""}
              </Badge>
              <Badge>
                {t("cognitive.attempts")}: {task.attempts}
              </Badge>
            </div>
            <MaintenanceResult result={task.result} />
            {task.last_error ? <Notice tone="bad">{task.last_error}</Notice> : null}
            <div className="pill-row">
              {task.status === "pending" || task.status === "failed" ? (
                <Button
                  variant="ghost"
                  disabled={busyId === task.id}
                  onClick={() => void run(task.id)}
                >
                  {t("cognitive.runTask")}
                </Button>
              ) : null}
              {task.status === "pending" ||
              task.status === "running" ||
              task.status === "failed" ? (
                <ConfirmButton
                  disabled={busyId === task.id}
                  onConfirm={() => void cancel(task.id)}
                >
                  {t("cognitive.cancelTask")}
                </ConfirmButton>
              ) : null}
            </div>
          </li>
        ))}
      </ul>
    </Card>
  );
}

// ----------------------------------------------------------- context package

function ContextPackageSection({ sessions }: { sessions: WorkingSession[] }) {
  const { t } = useI18n();
  const [task, setTask] = useState("");
  const [sessionId, setSessionId] = useState("");
  const [goal, setGoal] = useState("");
  const [budget, setBudget] = useState("800");
  const [maxItems, setMaxItems] = useState("8");
  const [packageValue, setPackageValue] = useState<ContextPackage | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showMarkdown, setShowMarkdown] = useState(false);

  async function assemble(event: FormEvent) {
    event.preventDefault();
    if (!task.trim()) return;
    setLoading(true);
    setError(null);
    try {
      const budgetValue = Number(budget);
      const itemsValue = Number(maxItems);
      setPackageValue(
        await api.cognitiveContextPackage({
          task: task.trim(),
          sessionId: sessionId || null,
          goal: goal.trim() || null,
          asOf: null,
          tokenBudget:
            Number.isFinite(budgetValue) && budgetValue > 0
              ? Math.floor(budgetValue)
              : 800,
          maxItems:
            Number.isFinite(itemsValue) && itemsValue > 0
              ? Math.floor(itemsValue)
              : 8,
          layers: [],
          includeEpisodes: true,
          includeProcedures: true,
        }),
      );
      setShowMarkdown(false);
    } catch (assembleError) {
      setError(errorText(assembleError));
    } finally {
      setLoading(false);
    }
  }

  return (
    <Card title={t("cognitive.contextPackage")}>
      <form className="form-grid" onSubmit={assemble}>
        <Field label={t("cognitive.task")}>
          <input
            value={task}
            placeholder={t("cognitive.taskPlaceholder")}
            onChange={(event) => setTask(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.session")}>
          <select
            value={sessionId}
            onChange={(event) => setSessionId(event.target.value)}
          >
            <option value="">{t("common.none")}</option>
            {sessions.map((session) => (
              <option key={session.id} value={session.id}>
                {session.goal?.trim() || shortId(session.id)}
              </option>
            ))}
          </select>
        </Field>
        <Field label={t("cognitive.goalOptional")}>
          <input value={goal} onChange={(event) => setGoal(event.target.value)} />
        </Field>
        <Field label={t("cognitive.contextBudget")}>
          <input
            className="number-input"
            type="number"
            min={1}
            value={budget}
            onChange={(event) => setBudget(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.maxItems")}>
          <input
            className="number-input"
            type="number"
            min={1}
            value={maxItems}
            onChange={(event) => setMaxItems(event.target.value)}
          />
        </Field>
        <div className="form-row">
          <Button type="submit" disabled={loading || !task.trim()}>
            {loading ? t("common.loading") : t("cognitive.assemblePackage")}
          </Button>
        </div>
      </form>
      {error ? <ErrorBanner message={error} /> : null}
      {packageValue ? (
        <div className="detail-stack">
          <div className="pill-row">
            <Badge tone="info">
              {t("cognitive.packageUsage", {
                used: packageValue.tokens_used,
                budget: packageValue.token_budget,
              })}
            </Badge>
            <Badge>
              {t("cognitive.contextOmitted", {
                count: packageValue.omitted.length,
              })}
            </Badge>
            {packageValue.lexical_fallback ? (
              <Badge tone="warn">{t("cognitive.lexicalFallback")}</Badge>
            ) : null}
            <span className="muted mono-small">
              {packageValue.tokenizer}
              {packageValue.exact_tokens ? " · exact" : " · estimated"}
            </span>
            <Button
              variant="ghost"
              onClick={() => setShowMarkdown((current) => !current)}
            >
              {showMarkdown
                ? t("cognitive.hideMarkdown")
                : t("cognitive.showMarkdown")}
            </Button>
          </div>

          {showMarkdown ? (
            <pre className="json-block" style={{ maxHeight: 320 }}>
              {packageMarkdown(packageValue)}
            </pre>
          ) : (
            <>
              {packageValue.items.length === 0 ? (
                <EmptyState title={t("cognitive.packageEmpty")} />
              ) : (
                <ul className="list">
                  {packageValue.items.map((item) => (
                    <li className="list-item" key={item.memory_id}>
                      <div className="pill-row">
                        <Badge tone="info">{layerLabel(t, item.layer)}</Badge>
                        <span className="mono-small">{item.memory_id}</span>
                        <ScoreBar value={item.score} label={t("common.score")} />
                        {item.truncated ? (
                          <Badge tone="warn">{t("common.truncated")}</Badge>
                        ) : null}
                        <span className="muted mono-small">
                          {item.tokens} / {item.full_tokens} {t("common.tokens")}
                        </span>
                      </div>
                      <div>{item.content}</div>
                      <div className="muted small">{item.explanation}</div>
                      {item.provenance.length > 0 ? (
                        <div className="mono-small">
                          {item.provenance.slice(0, 6).join(" · ")}
                        </div>
                      ) : null}
                    </li>
                  ))}
                </ul>
              )}

              {packageValue.omitted.length > 0 ? (
                <>
                  <h4 className="section-title">{t("cognitive.omitted")}</h4>
                  <ul className="list">
                    {packageValue.omitted.slice(0, 10).map((item, index) => (
                      <li className="list-item" key={`${item.memory_id}-${index}`}>
                        <div className="pill-row">
                          <Badge tone="warn">{layerLabel(t, item.layer)}</Badge>
                          <span className="mono-small">{item.memory_id}</span>
                          <span className="muted small">{item.reason}</span>
                        </div>
                      </li>
                    ))}
                  </ul>
                  {packageValue.omitted.length > 10 ? (
                    <p className="muted small">
                      {t("cognitive.moreOmitted", {
                        count: packageValue.omitted.length - 10,
                      })}
                    </p>
                  ) : null}
                </>
              ) : null}

              <h4 className="section-title">{t("cognitive.expansion")}</h4>
              <div className="pill-row">
                <Badge tone={packageValue.expansion.can_expand ? "good" : "neutral"}>
                  {packageValue.expansion.can_expand
                    ? t("cognitive.canExpand")
                    : t("cognitive.cannotExpand")}
                </Badge>
                <Badge>
                  {t("cognitive.remainingBudget", {
                    count: packageValue.expansion.remaining_budget,
                  })}
                </Badge>
              </div>
              {packageValue.expansion.suggested_queries.length > 0 ? (
                <ul className="list">
                  {packageValue.expansion.suggested_queries.map((query) => (
                    <li className="list-item mono-small" key={query}>
                      {query}
                    </li>
                  ))}
                </ul>
              ) : null}
            </>
          )}
        </div>
      ) : null}
    </Card>
  );
}

// ------------------------------------------------------------------ feedback

function FeedbackSection() {
  const { t, dateTime } = useI18n();
  const [task, setTask] = useState("");
  const [agentId, setAgentId] = useState("");
  const [useful, setUseful] = useState("");
  const [irrelevant, setIrrelevant] = useState("");
  const [outdated, setOutdated] = useState("");
  const [newInformation, setNewInformation] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [outcome, setOutcome] = useState<FeedbackOutcome | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [filterAgent, setFilterAgent] = useState("");
  const [feedbackList, setFeedbackList] = useState<TaskFeedback[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reverted, setReverted] = useState<number | null>(null);
  const [revertError, setRevertError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setFeedbackList(await api.cognitiveFeedbackList(filterAgent.trim() || null, 25));
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, [filterAgent]);

  useEffect(() => {
    void load();
  }, [load]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!task.trim()) return;
    setSubmitting(true);
    setSubmitError(null);
    setOutcome(null);
    try {
      const value = await api.cognitiveFeedbackRecord({
        task: task.trim(),
        agentId: agentId.trim() || null,
        projectId: null,
        sessionId: null,
        taskOutcome: null,
        usefulMemoryIds: parseIds(useful),
        irrelevantMemoryIds: parseIds(irrelevant),
        missingInformation: [],
        outdatedMemoryIds: parseIds(outdated),
        correctedMemoryIds: [],
        expandedMemoryIds: [],
        successfulProcedureIds: [],
        failedProcedureIds: [],
        newKnowledge: newInformation
          .split("\n")
          .map((line) => line.trim())
          .filter(Boolean),
        selfEvaluation: null,
        apply: true,
      });
      setOutcome(value);
      setUseful("");
      setIrrelevant("");
      setOutdated("");
      setNewInformation("");
      await load();
    } catch (submitFailure) {
      setSubmitError(errorText(submitFailure));
    } finally {
      setSubmitting(false);
    }
  }

  async function revert(id: string) {
    setRevertError(null);
    try {
      setReverted(await api.cognitiveFeedbackRevert(id));
      await load();
    } catch (revertFailure) {
      setRevertError(errorText(revertFailure));
    }
  }

  return (
    <Card title={t("cognitive.feedbackTask")}>
      <form className="form-grid" onSubmit={submit}>
        <Field label={t("cognitive.feedbackTask")}>
          <input
            value={task}
            placeholder={t("cognitive.taskPlaceholder")}
            onChange={(event) => setTask(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.agent")}>
          <input
            value={agentId}
            placeholder={t("cognitive.agentPlaceholder")}
            onChange={(event) => setAgentId(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.usefulIds")} hint={t("cognitive.idsHint")}>
          <input value={useful} onChange={(event) => setUseful(event.target.value)} />
        </Field>
        <Field label={t("cognitive.irrelevantIds")} hint={t("cognitive.idsHint")}>
          <input
            value={irrelevant}
            onChange={(event) => setIrrelevant(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.outdatedIds")} hint={t("cognitive.idsHint")}>
          <input
            value={outdated}
            onChange={(event) => setOutdated(event.target.value)}
          />
        </Field>
        <Field label={t("cognitive.newInformation")}>
          <textarea
            value={newInformation}
            placeholder={t("cognitive.newInformationPlaceholder")}
            onChange={(event) => setNewInformation(event.target.value)}
          />
        </Field>
        {submitError ? <ErrorBanner message={submitError} /> : null}
        <div className="form-row">
          <Button type="submit" disabled={submitting || !task.trim()}>
            {submitting ? t("common.saving") : t("cognitive.submitFeedback")}
          </Button>
        </div>
      </form>
      {outcome ? (
        <Notice tone="good">
          {t("cognitive.feedbackRecorded", {
            adjustments: outcome.adjustments.length,
          })}
        </Notice>
      ) : null}

      <div className="section-head">
        <h3 className="section-title">{t("cognitive.recentFeedback")}</h3>
        <Field label={t("cognitive.agent")}>
          <input
            value={filterAgent}
            placeholder={t("cognitive.agentPlaceholder")}
            onChange={(event) => setFilterAgent(event.target.value)}
          />
        </Field>
      </div>
      {loading ? <Loading /> : null}
      {error ? <ErrorBanner message={error} /> : null}
      {revertError ? <ErrorBanner message={revertError} /> : null}
      {reverted !== null ? (
        <Notice tone="info">
          {t("cognitive.feedbackReverted", { count: reverted })}
        </Notice>
      ) : null}
      {!loading && !error && feedbackList.length === 0 ? (
        <EmptyState title={t("cognitive.noFeedback")} />
      ) : null}
      <ul className="list">
        {feedbackList.map((entry) => (
          <li className="list-item" key={entry.id}>
            <div className="pill-row">
              <Badge tone={entry.applied ? "good" : "neutral"}>
                {entry.applied ? t("cognitive.applied") : t("cognitive.notApplied")}
              </Badge>
              <span className="mono-small">{entry.agent_id ?? "desktop"}</span>
              <span className="muted small">{dateTime(entry.created_at)}</span>
            </div>
            <div>{entry.task}</div>
            {entry.useful_memory_ids.length > 0 ? (
              <div className="mono-small">
                {t("cognitive.usefulIds")}:{" "}
                {entry.useful_memory_ids.map(shortId).join(", ")}
              </div>
            ) : null}
            {entry.irrelevant_memory_ids.length > 0 ? (
              <div className="mono-small">
                {t("cognitive.irrelevantIds")}:{" "}
                {entry.irrelevant_memory_ids.map(shortId).join(", ")}
              </div>
            ) : null}
            {entry.outdated_memory_ids.length > 0 ? (
              <div className="mono-small">
                {t("cognitive.outdatedIds")}:{" "}
                {entry.outdated_memory_ids.map(shortId).join(", ")}
              </div>
            ) : null}
            {entry.new_knowledge.length > 0 ? (
              <ul className="muted small">
                {entry.new_knowledge.map((line, index) => (
                  <li key={index}>{line}</li>
                ))}
              </ul>
            ) : null}
            {entry.applied ? (
              <ConfirmButton onConfirm={() => void revert(entry.id)}>
                {t("cognitive.revertFeedback")}
              </ConfirmButton>
            ) : null}
          </li>
        ))}
      </ul>
    </Card>
  );
}

// ---------------------------------------------------------------- protection

interface LimitDraft {
  maxCreationsPerHour: string;
  maxProposalsPerHour: string;
  maxOpenWorkingSessions: string;
  maxReflectionProposals: string;
  maxEventsPerRun: string;
  maxAutoImportance: string;
}

const EMPTY_LIMIT_DRAFT: LimitDraft = {
  maxCreationsPerHour: "",
  maxProposalsPerHour: "",
  maxOpenWorkingSessions: "",
  maxReflectionProposals: "",
  maxEventsPerRun: "",
  maxAutoImportance: "",
};

function draftFromLimit(limit: MemoryLimits): LimitDraft {
  const text = (value: number | null) => (value === null ? "" : String(value));
  return {
    maxCreationsPerHour: text(limit.max_creations_per_hour),
    maxProposalsPerHour: text(limit.max_proposals_per_hour),
    maxOpenWorkingSessions: text(limit.max_open_working_sessions),
    maxReflectionProposals: text(limit.max_reflection_proposals),
    maxEventsPerRun: text(limit.max_events_per_run),
    maxAutoImportance: text(limit.max_auto_importance),
  };
}

function ProtectionSection() {
  const { t, dateTime } = useI18n();
  const [limits, setLimits] = useState<MemoryLimits[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [scopeKind, setScopeKind] = useState<LimitScopeKind>("global");
  const [scopeId, setScopeId] = useState("");
  const [draft, setDraft] = useState<LimitDraft>(EMPTY_LIMIT_DRAFT);
  const [protectedKinds, setProtectedKinds] = useState<CognitiveLayer[]>([]);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setLimits(await api.cognitiveLimits());
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const maxAutoText = draft.maxAutoImportance.trim();
  const maxAutoValue = parseOptionalNumber(draft.maxAutoImportance);
  const maxAutoValid =
    maxAutoText === "" ||
    (maxAutoValue !== null && maxAutoValue >= 0 && maxAutoValue <= 1);
  const scopeValid = scopeKind === "global" || scopeId.trim() !== "";

  function update(field: keyof LimitDraft, value: string) {
    setDraft((current) => ({ ...current, [field]: value }));
  }

  function edit(limit: MemoryLimits) {
    setScopeKind(limit.scope.kind);
    setScopeId(limit.scope.id);
    setDraft(draftFromLimit(limit));
    setProtectedKinds(limit.protected_kinds);
    setSaved(false);
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!scopeValid || !maxAutoValid) return;
    setSaving(true);
    setSaveError(null);
    setSaved(false);
    try {
      await api.cognitiveLimitSet({
        scopeKind,
        scopeId: scopeKind === "global" ? "" : scopeId.trim(),
        maxCreationsPerHour: parseOptionalNumber(draft.maxCreationsPerHour),
        maxProposalsPerHour: parseOptionalNumber(draft.maxProposalsPerHour),
        maxOpenWorkingSessions: parseOptionalNumber(draft.maxOpenWorkingSessions),
        maxReflectionProposals: parseOptionalNumber(draft.maxReflectionProposals),
        maxEventsPerRun: parseOptionalNumber(draft.maxEventsPerRun),
        maxAutoImportance: maxAutoValue,
        protectedKinds,
      });
      setSaved(true);
      await load();
    } catch (saveFailure) {
      setSaveError(errorText(saveFailure));
    } finally {
      setSaving(false);
    }
  }

  async function remove(limit: MemoryLimits) {
    setDeleteError(null);
    try {
      await api.cognitiveLimitDelete(limit.scope.kind, limit.scope.id);
      await load();
    } catch (deleteFailure) {
      setDeleteError(errorText(deleteFailure));
    }
  }

  return (
    <Card title={t("cognitive.protection")}>
      <form className="stack" onSubmit={save}>
        <div className="form-grid">
          <Field label={t("cognitive.scope")}>
            <select
              value={scopeKind}
              onChange={(event) => setScopeKind(event.target.value as LimitScopeKind)}
            >
              {LIMIT_SCOPE_KINDS.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("cognitive.scopeId")}>
            <input
              value={scopeId}
              disabled={scopeKind === "global"}
              placeholder={t("cognitive.scopeIdPlaceholder")}
              onChange={(event) => setScopeId(event.target.value)}
            />
          </Field>
          <Field label={t("cognitive.creationsPerHour")}>
            <input
              className="number-input"
              type="number"
              min={0}
              value={draft.maxCreationsPerHour}
              onChange={(event) => update("maxCreationsPerHour", event.target.value)}
            />
          </Field>
          <Field label={t("cognitive.proposalsPerHour")}>
            <input
              className="number-input"
              type="number"
              min={0}
              value={draft.maxProposalsPerHour}
              onChange={(event) => update("maxProposalsPerHour", event.target.value)}
            />
          </Field>
          <Field label={t("cognitive.workingSessionsLimit")}>
            <input
              className="number-input"
              type="number"
              min={0}
              value={draft.maxOpenWorkingSessions}
              onChange={(event) => update("maxOpenWorkingSessions", event.target.value)}
            />
          </Field>
          <Field label={t("cognitive.reflectionProposals")}>
            <input
              className="number-input"
              type="number"
              min={0}
              value={draft.maxReflectionProposals}
              onChange={(event) => update("maxReflectionProposals", event.target.value)}
            />
          </Field>
          <Field label={t("cognitive.eventsPerRun")}>
            <input
              className="number-input"
              type="number"
              min={1}
              value={draft.maxEventsPerRun}
              onChange={(event) => update("maxEventsPerRun", event.target.value)}
            />
          </Field>
          <Field label={t("cognitive.maxImportance")}>
            <input
              className="number-input"
              type="number"
              min={0}
              max={1}
              step={0.05}
              value={draft.maxAutoImportance}
              placeholder="0.0 – 1.0"
              onChange={(event) => update("maxAutoImportance", event.target.value)}
            />
          </Field>
        </div>
        <CheckGroup
          legend={t("cognitive.protectedLayers")}
          options={LAYERS}
          selected={protectedKinds}
          onToggle={(value) =>
            setProtectedKinds((current) => toggle(current, value))
          }
          label={(value) => layerLabel(t, value)}
        />
        {!maxAutoValid ? (
          <ErrorBanner message={t("cognitive.maxImportanceHint")} />
        ) : null}
        {saveError ? <ErrorBanner message={saveError} /> : null}
        {saved ? <Notice tone="good">{t("cognitive.limitsSaved")}</Notice> : null}
        <div className="form-row">
          <Button type="submit" disabled={saving || !scopeValid || !maxAutoValid}>
            {saving ? t("common.saving") : t("cognitive.saveLimits")}
          </Button>
        </div>
      </form>

      <h3 className="section-title">{t("cognitive.limits")}</h3>
      {loading ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={() => void load()}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {deleteError ? <ErrorBanner message={deleteError} /> : null}
      {!loading && !error && limits.length === 0 ? (
        <EmptyState title={t("cognitive.noLimits")} />
      ) : null}
      <ul className="list">
        {limits.map((limit) => (
          <li className="list-item" key={limit.id}>
            <div className="pill-row">
              <Badge tone="info">{limit.scope.kind}</Badge>
              <span className="mono-small">
                {limit.scope.id || t("cognitive.scopeKind.global")}
              </span>
              <span className="muted small">{dateTime(limit.updated_at)}</span>
            </div>
            <div className="pill-row">
              <Badge>
                {t("cognitive.creationsPerHour")}:{" "}
                {limit.max_creations_per_hour ?? "∞"}
              </Badge>
              <Badge>
                {t("cognitive.proposalsPerHour")}:{" "}
                {limit.max_proposals_per_hour ?? "∞"}
              </Badge>
              {limit.protected_kinds.length > 0 ? (
                <Badge tone="warn">
                  {limit.protected_kinds.map((value) => layerLabel(t, value)).join(", ")}
                </Badge>
              ) : null}
            </div>
            <div className="pill-row">
              <Button variant="ghost" onClick={() => edit(limit)}>
                {t("cognitive.editLimit")}
              </Button>
              <ConfirmButton onConfirm={() => void remove(limit)}>
                {t("cognitive.deleteLimit")}
              </ConfirmButton>
            </div>
          </li>
        ))}
      </ul>
    </Card>
  );
}

// ------------------------------------------------------------ score weights

function ScoreWeightsSection() {
  const { t } = useI18n();
  const [draft, setDraft] = useState<ScoreDraft | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const weights = await api.cognitiveScoreWeights();
      const next = {} as ScoreDraft;
      for (const signal of SCORE_SIGNALS) {
        next[signal] = String(weights[signal]);
      }
      setDraft(next);
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  function update(signal: ScoreSignal, value: string) {
    setDraft((current) => (current ? { ...current, [signal]: value } : current));
  }

  const invalid =
    draft === null
      ? []
      : SCORE_SIGNALS.filter((signal) => {
          const text = draft[signal].trim();
          const value = Number(text);
          return text === "" || !Number.isFinite(value) || value < 0;
        });
  const parsed: MemoryScoreWeights | null =
    draft === null
      ? null
      : {
          novelty: Number(draft.novelty),
          goal_relevance: Number(draft.goal_relevance),
          long_term_usefulness: Number(draft.long_term_usefulness),
          recurrence: Number(draft.recurrence),
          user_importance: Number(draft.user_importance),
          source_reliability: Number(draft.source_reliability),
          confidence: Number(draft.confidence),
          temporal_freshness: Number(draft.temporal_freshness),
          retrieval_frequency: Number(draft.retrieval_frequency),
          relationship_density: Number(draft.relationship_density),
          contradiction_risk: Number(draft.contradiction_risk),
        };
  const positiveSum =
    parsed === null
      ? 0
      : SCORE_SIGNALS.filter((signal) => signal !== "contradiction_risk").reduce(
          (sum, signal) => sum + parsed[signal],
          0,
        );
  const valid = draft !== null && invalid.length === 0 && positiveSum > 0;

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!parsed || !valid) return;
    setSaving(true);
    setSaveError(null);
    setSaved(false);
    try {
      await api.cognitiveScoreWeightsSet(parsed);
      setSaved(true);
    } catch (saveFailure) {
      setSaveError(errorText(saveFailure));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Card title={t("cognitive.scoreWeights")}>
      {loading ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={() => void load()}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}
      {draft ? (
        <form className="stack" onSubmit={save}>
          <div className="form-grid">
            {SCORE_SIGNALS.map((signal) => (
              <Field
                key={signal}
                label={t(`cognitive.signal.${signal}`)}
                hint={
                  invalid.includes(signal)
                    ? t("cognitive.weightInvalid")
                    : undefined
                }
              >
                <input
                  className="number-input"
                  type="number"
                  min={0}
                  step={0.01}
                  value={draft[signal]}
                  onChange={(event) => update(signal, event.target.value)}
                />
              </Field>
            ))}
          </div>
          <div className="pill-row">
            <Badge tone={positiveSum > 0 ? "info" : "bad"}>
              {t("cognitive.positiveWeightSum", { sum: positiveSum.toFixed(2) })}
            </Badge>
          </div>
          {positiveSum <= 0 ? (
            <ErrorBanner message={t("cognitive.weightsNeedPositive")} />
          ) : null}
          {saveError ? <ErrorBanner message={saveError} /> : null}
          {saved ? <Notice tone="good">{t("cognitive.weightsSaved")}</Notice> : null}
          <div className="form-row">
            <Button type="submit" disabled={saving || !valid}>
              {saving ? t("common.saving") : t("cognitive.saveWeights")}
            </Button>
          </div>
        </form>
      ) : null}
    </Card>
  );
}

// ------------------------------------------------------ memory intelligence

function MemoryIntelligenceSection() {
  const { t, dateTime } = useI18n();
  const [report, setReport] = useState<MemoryIntelligenceReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setReport(await api.memoryIntelligence(20));
      setError(null);
    } catch (loadError) {
      setError(errorText(loadError));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function toggle(enabled: boolean) {
    setBusy(true);
    setActionError(null);
    try {
      await api.retrievalLearningSetEnabled(enabled);
      await load();
    } catch (failure) {
      setActionError(errorText(failure));
    } finally {
      setBusy(false);
    }
  }

  async function reset() {
    setBusy(true);
    setActionError(null);
    try {
      await api.retrievalLearningReset(null);
      await load();
    } catch (failure) {
      setActionError(errorText(failure));
    } finally {
      setBusy(false);
    }
  }

  async function runEvolution() {
    setBusy(true);
    setActionError(null);
    try {
      await api.memoryEvolutionRun(null, 100, true);
      await load();
    } catch (failure) {
      setActionError(errorText(failure));
    } finally {
      setBusy(false);
    }
  }

  async function revert(historyId: number) {
    setBusy(true);
    setActionError(null);
    try {
      await api.retrievalLearningRevert(historyId);
      await load();
    } catch (failure) {
      setActionError(errorText(failure));
    } finally {
      setBusy(false);
    }
  }

  const revertible = (report?.recent_improvements ?? []).find(
    (entry) =>
      entry.kind === "retrieval_learning" &&
      typeof entry.id === "number" &&
      !entry.reverted_at,
  );

  return (
    <Card>
      <div className="section-head">
        <h3 className="section-title">{t("cognitive.intelligence")}</h3>
        <div className="pill-row">
          <Button
            variant="ghost"
            disabled={busy || !report}
            onClick={() => void toggle(!(report?.adaptive.enabled ?? true))}
          >
            {report?.adaptive.enabled
              ? t("cognitive.disableLearning")
              : t("cognitive.enableLearning")}
          </Button>
          <ConfirmButton variant="ghost" disabled={busy} onConfirm={() => void reset()}>
            {t("cognitive.resetLearning")}
          </ConfirmButton>
          <Button variant="ghost" disabled={busy} onClick={() => void runEvolution()}>
            {t("cognitive.runEvolution")}
          </Button>
          <Button variant="ghost" disabled={loading} onClick={() => void load()}>
            {t("common.refresh")}
          </Button>
        </div>
      </div>
      {error ? <ErrorBanner message={error} /> : null}
      {actionError ? <ErrorBanner message={actionError} /> : null}
      {loading && !report ? <Loading label={t("common.loading")} /> : null}
      {report ? (
        <div className="stack-tight">
          <div className="pill-row">
            <Badge>
              {report.adaptive.enabled
                ? t("cognitive.learningOn")
                : t("cognitive.learningOff")}
            </Badge>
            <Badge>
              {t("cognitive.learningContexts")}: {report.progress.contexts}
            </Badge>
            <Badge>
              {t("cognitive.learningSamples")}: {report.progress.samples}
            </Badge>
            <Badge>
              {t("cognitive.learningUpdates")}: {report.progress.updates}
            </Badge>
          </div>

          <div className="grid grid-auto">
            <div>
              <h4 className="section-title">{t("cognitive.mostUseful")}</h4>
              {report.most_useful.length === 0 ? (
                <EmptyState title={t("cognitive.noUtilityYet")} />
              ) : (
                <ul className="list">
                  {report.most_useful.map((entry) => (
                    <li className="list-item" key={entry.memory_id}>
                      <div className="pill-row">
                        <Badge>{entry.effective_utility.toFixed(2)}</Badge>
                        <span className="muted small">
                          {t("cognitive.retrievedTimes", {
                            count: entry.retrieval_count,
                          })}
                        </span>
                      </div>
                      <div>{entry.content}</div>
                      {entry.explanation[0] ? (
                        <div className="muted small">{entry.explanation[0]}</div>
                      ) : null}
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <div>
              <h4 className="section-title">{t("cognitive.underusedValuable")}</h4>
              {report.underused_valuable.length === 0 ? (
                <EmptyState title={t("cognitive.noUnderused")} />
              ) : (
                <ul className="list">
                  {report.underused_valuable.map((entry) => (
                    <li className="list-item" key={entry.memory_id}>
                      <Badge>{entry.long_term.toFixed(2)}</Badge> {entry.content}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>

          <div className="grid grid-auto">
            <div>
              <h4 className="section-title">{t("cognitive.retrievedTogether")}</h4>
              {report.frequently_retrieved_together.length === 0 ? (
                <EmptyState title={t("cognitive.noPairs")} />
              ) : (
                <ul className="list">
                  {report.frequently_retrieved_together.slice(0, 6).map((pair, index) => (
                    <li className="list-item" key={`${String(pair.memory_a)}-${index}`}>
                      <Badge>{String(pair.count)}x</Badge>{" "}
                      {String(pair.memory_a_content ?? pair.memory_a)} +{" "}
                      {String(pair.memory_b_content ?? pair.memory_b)}
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <div>
              <h4 className="section-title">{t("cognitive.knowledgeGaps")}</h4>
              {report.knowledge_gaps.length === 0 ? (
                <EmptyState title={t("cognitive.noGaps")} />
              ) : (
                <ul className="list">
                  {report.knowledge_gaps.map((gap) => (
                    <li className="list-item" key={gap.text}>
                      <Badge>{gap.occurrences}x</Badge> {gap.text}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>

          <div className="grid grid-auto">
            <div>
              <h4 className="section-title">{t("cognitive.staleOrConflicting")}</h4>
              {report.outdated_or_conflicting.length === 0 ? (
                <EmptyState title={t("cognitive.noneStale")} />
              ) : (
                <ul className="list">
                  {report.outdated_or_conflicting.map((signal) => (
                    <li className="list-item" key={signal.memory_id}>
                      <div className="muted small">{signal.reason}</div>
                      <div>{signal.content}</div>
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <div>
              <h4 className="section-title">{t("cognitive.evolutionProposals")}</h4>
              {report.evolution_proposals.length === 0 ? (
                <EmptyState title={t("cognitive.noEvolutionProposals")} />
              ) : (
                <ul className="list">
                  {report.evolution_proposals.map((proposal) => (
                    <li className="list-item" key={proposal.id}>
                      <div className="pill-row">
                        <Badge>{proposal.kind}</Badge>
                        <Badge>{proposal.status}</Badge>
                      </div>
                      <div>{proposal.rationale}</div>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>

          <div>
            <h4 className="section-title">{t("cognitive.recentImprovements")}</h4>
            {report.recent_improvements.length === 0 ? (
              <EmptyState title={t("cognitive.noImprovements")} />
            ) : (
              <ul className="list">
                {report.recent_improvements.slice(0, 8).map((entry, index) => (
                  <li className="list-item" key={`${String(entry.kind)}-${String(entry.id)}-${index}`}>
                    <div className="pill-row">
                      <Badge>{String(entry.kind)}</Badge>
                      {typeof entry.created_at === "string" ? (
                        <span className="muted small">
                          {dateTime(entry.created_at)}
                        </span>
                      ) : null}
                      {entry.kind === "retrieval_learning" &&
                      typeof entry.id === "number" &&
                      !entry.reverted_at ? (
                        <Button
                          variant="ghost"
                          disabled={busy}
                          onClick={() => void revert(entry.id as number)}
                        >
                          {t("cognitive.revertLearning")}
                        </Button>
                      ) : null}
                      {entry.reverted_at ? (
                        <Badge>{t("cognitive.reverted")}</Badge>
                      ) : null}
                    </div>
                    <div className="muted small">{String(entry.reason ?? "")}</div>
                  </li>
                ))}
              </ul>
            )}
            {revertible ? null : (
              <div className="muted small">{t("cognitive.nothingToRevert")}</div>
            )}
          </div>
        </div>
      ) : null}
    </Card>
  );
}

// ---------------------------------------------------------------------- page

export default function CognitiveHub() {
  const { t } = useI18n();
  const [overview, setOverview] = useState<CognitiveOverview | null>(null);
  const [overviewLoading, setOverviewLoading] = useState(true);
  const [overviewError, setOverviewError] = useState<string | null>(null);
  const [sessions, setSessions] = useState<WorkingSession[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(true);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [includeClosed, setIncludeClosed] = useState(false);

  const loadOverview = useCallback(async () => {
    setOverviewLoading(true);
    try {
      setOverview(await api.cognitiveOverview());
      setOverviewError(null);
    } catch (loadError) {
      setOverviewError(errorText(loadError));
    } finally {
      setOverviewLoading(false);
    }
  }, []);

  const loadSessions = useCallback(async () => {
    setSessionsLoading(true);
    try {
      setSessions(await api.workingSessions(includeClosed));
      setSessionsError(null);
    } catch (loadError) {
      setSessionsError(errorText(loadError));
    } finally {
      setSessionsLoading(false);
    }
  }, [includeClosed]);

  useEffect(() => {
    void loadOverview();
  }, [loadOverview]);

  useEffect(() => {
    void loadSessions();
  }, [loadSessions]);

  const reloadBoth = useCallback(() => {
    void loadOverview();
    void loadSessions();
  }, [loadOverview, loadSessions]);

  return (
    <>
      <PageHeader
        title={t("cognitive.title")}
        subtitle={t("cognitive.subtitle")}
        actions={
          <Button variant="ghost" onClick={reloadBoth}>
            {t("common.refresh")}
          </Button>
        }
      />
      <div className="stack">
        <OverviewSection
          overview={overview}
          loading={overviewLoading}
          error={overviewError}
          onRetry={() => void loadOverview()}
        />
        <MemoryActivitySection />
        <MemoryIntelligenceSection />
        <WorkingSection
          sessions={sessions}
          sessionsLoading={sessionsLoading}
          sessionsError={sessionsError}
          includeClosed={includeClosed}
          onIncludeClosedChange={setIncludeClosed}
          onReloadSessions={() => void loadSessions()}
          onChanged={reloadBoth}
        />
        <ContextPackageSection sessions={sessions} />
        <MaintenanceSection />
        <FeedbackSection />
        <ProposalsSection onChanged={() => void loadOverview()} />
        <AutonomySection
          resolved={overview?.autonomy ?? null}
          onChanged={() => void loadOverview()}
        />
        <ProtectionSection />
        <ScoreWeightsSection />
        <ReflectionSection onChanged={() => void loadOverview()} />
        <ObserveSection
          sessions={sessions}
          onChanged={reloadBoth}
        />
        <InspectSection />
      </div>
    </>
  );
}

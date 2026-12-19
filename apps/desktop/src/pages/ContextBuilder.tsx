import { useState } from "react";
import type { FormEvent } from "react";
import { api } from "../api";
import type { AssembledContext, HandoffPackage } from "../types";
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
import { useI18n } from "../i18n";
import "./workspace.css";

type Tab = "context" | "handoff";
type Profile = "minimal" | "balanced" | "comprehensive";

const PROFILES: Profile[] = ["minimal", "balanced", "comprehensive"];

function parsePositive(value: string): number | null {
  const parsed = Number(value);
  return value.trim() !== "" && Number.isFinite(parsed) && parsed > 0
    ? Math.floor(parsed)
    : null;
}

function TokenMeter({
  used,
  budget,
}: {
  used: number;
  budget: number;
}) {
  const { t } = useI18n();
  const percent = Math.min(
    100,
    Math.round((used / Math.max(budget, 1)) * 100),
  );
  return (
    <div className="stack">
      <div className="pill-row">
        <span className="mono">
          {t("context.tokenMeter.usage", {
            used: String(used),
            budget: String(budget),
          })}
        </span>
        <Badge tone={percent >= 100 ? "warn" : "good"}>{percent}%</Badge>
      </div>
      <div
        className="token-meter"
        role="meter"
        aria-label={t("context.tokenMeter.label")}
        aria-valuemin={0}
        aria-valuemax={budget}
        aria-valuenow={used}
      >
        <div className="token-meter-fill" style={{ width: `${percent}%` }} />
      </div>
    </div>
  );
}

export default function ContextBuilder() {
  const { t, tp } = useI18n();
  const [tab, setTab] = useState<Tab>("context");
  const [task, setTask] = useState("");

  const [profile, setProfile] = useState<Profile>("balanced");
  const [budget, setBudget] = useState("");
  const [maxMemories, setMaxMemories] = useState("");
  const [includeSources, setIncludeSources] = useState(true);
  const [assembling, setAssembling] = useState(false);
  const [contextError, setContextError] = useState<string | null>(null);
  const [context, setContext] = useState<AssembledContext | null>(null);

  const [handoffBudget, setHandoffBudget] = useState("2000");
  const [handoffMaxItems, setHandoffMaxItems] = useState("12");
  const [building, setBuilding] = useState(false);
  const [handoffError, setHandoffError] = useState<string | null>(null);
  const [handoff, setHandoff] = useState<HandoffPackage | null>(null);

  async function assemble(event: FormEvent) {
    event.preventDefault();
    const trimmed = task.trim();
    if (!trimmed) return;
    setAssembling(true);
    setContextError(null);
    try {
      const result = await api.assembleContext({
        task: trimmed,
        profile,
        budget: parsePositive(budget),
        maxMemories: parsePositive(maxMemories),
        includeSources,
      });
      setContext(result);
    } catch (error) {
      setContextError(String(error));
    } finally {
      setAssembling(false);
    }
  }

  async function buildHandoff(event: FormEvent) {
    event.preventDefault();
    const trimmed = task.trim();
    if (!trimmed) return;
    setBuilding(true);
    setHandoffError(null);
    try {
      const result = await api.buildHandoff({
        task: trimmed,
        budget: parsePositive(handoffBudget) ?? 2000,
        maxItems: parsePositive(handoffMaxItems) ?? 12,
      });
      setHandoff(result);
    } catch (error) {
      setHandoffError(String(error));
    } finally {
      setBuilding(false);
    }
  }

  return (
    <>
      <PageHeader
        title={t("context.title")}
        subtitle={t("context.subtitle")}
      />

      <Card>
        <Field label={t("context.task")}>
          <textarea
            value={task}
            onChange={(event) => setTask(event.target.value)}
            placeholder={t("context.taskPlaceholder")}
          />
        </Field>
        <div
          className="tabs"
          role="tablist"
          aria-label={t("context.outputTabs")}
        >
          <button
            type="button"
            role="tab"
            aria-selected={tab === "context"}
            className={`tab${tab === "context" ? " active" : ""}`}
            onClick={() => setTab("context")}
          >
            {t("context.tab.context")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "handoff"}
            className={`tab${tab === "handoff" ? " active" : ""}`}
            onClick={() => setTab("handoff")}
          >
            {t("context.tab.handoff")}
          </button>
        </div>

        {tab === "context" ? (
          <form className="stack" onSubmit={assemble}>
            <div className="filter-row">
              <Field label={t("common.profile")}>
                <select
                  value={profile}
                  onChange={(event) => setProfile(event.target.value as Profile)}
                >
                  {PROFILES.map((value) => (
                    <option key={value} value={value}>
                      {t(`context.profile.${value}`)}
                    </option>
                  ))}
                </select>
              </Field>
              <Field
                label={t("context.tokenBudget")}
                hint={t("context.profileDefaultHint")}
              >
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={budget}
                  onChange={(event) => setBudget(event.target.value)}
                  placeholder={t("context.auto")}
                />
              </Field>
              <Field
                label={t("context.maxMemories")}
                hint={t("context.profileDefaultHint")}
              >
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={maxMemories}
                  onChange={(event) => setMaxMemories(event.target.value)}
                  placeholder={t("context.auto")}
                />
              </Field>
              <label className="checkbox-row">
                <input
                  type="checkbox"
                  checked={includeSources}
                  onChange={(event) => setIncludeSources(event.target.checked)}
                />
                {t("context.includeSources")}
              </label>
            </div>
            <div className="pill-row">
              <Button type="submit" disabled={assembling || !task.trim()}>
                {assembling ? t("context.assembling") : t("context.assemble")}
              </Button>
            </div>
          </form>
        ) : (
          <form className="stack" onSubmit={buildHandoff}>
            <div className="filter-row">
              <Field label={t("context.tokenBudget")}>
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={handoffBudget}
                  onChange={(event) => setHandoffBudget(event.target.value)}
                />
              </Field>
              <Field label={t("context.maxItems")}>
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={handoffMaxItems}
                  onChange={(event) => setHandoffMaxItems(event.target.value)}
                />
              </Field>
            </div>
            <div className="pill-row">
              <Button type="submit" disabled={building || !task.trim()}>
                {building ? t("context.building") : t("context.buildHandoff")}
              </Button>
            </div>
          </form>
        )}
      </Card>

      {tab === "context" ? (
        <Card title={t("context.assembled.title")}>
          {assembling ? (
            <Loading label={t("context.assembled.loading")} />
          ) : null}
          {contextError ? <ErrorBanner message={contextError} /> : null}
          {!assembling && !contextError && !context ? (
            <EmptyState
              title={t("context.assembled.emptyTitle")}
              description={t("context.assembled.emptyDescription")}
            />
          ) : null}
          {context ? (
            <div className="stack">
              <TokenMeter
                used={context.tokens_used}
                budget={context.token_budget}
              />
              <div className="pill-row">
                <Badge tone="info">
                  {t("context.profileBadge", { profile: context.profile })}
                </Badge>
                <Badge tone="neutral">
                  {t("context.tokenizerBadge", {
                    tokenizer: context.tokenizer,
                  })}
                </Badge>
                <Badge tone={context.exact_tokens ? "good" : "warn"}>
                  {context.exact_tokens
                    ? t("context.exactTokens")
                    : t("context.estimatedTokens")}
                </Badge>
                {context.progressive_expanded ? (
                  <Badge tone="info">{t("context.progressive")}</Badge>
                ) : null}
                {context.graph_expanded ? (
                  <Badge tone="info">{t("context.graphExpanded")}</Badge>
                ) : null}
              </div>
              <div className="stat-strip">
                <div className="stat-chip">
                  <span className="stat-value">
                    {context.memories_considered}
                  </span>
                  <span className="stat-label">
                    {t("context.stats.considered")}
                  </span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.memories_included}</span>
                  <span className="stat-label">
                    {t("context.stats.included")}
                  </span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.memories_dropped}</span>
                  <span className="stat-label">
                    {t("context.stats.dropped")}
                  </span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.sources_included}</span>
                  <span className="stat-label">{t("common.sources")}</span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.duplicates_removed}</span>
                  <span className="stat-label">
                    {t("context.stats.duplicates")}
                  </span>
                </div>
              </div>
              {context.sections.length === 0 ? (
                <EmptyState
                  title={t("context.sections.emptyTitle")}
                  description={t("context.sections.emptyDescription")}
                />
              ) : (
                <div className="list">
                  {context.sections.map((section, index) => (
                    <div
                      className="section-block"
                      key={`${section.label}-${index}`}
                    >
                      <div className="section-head">
                        <strong>{section.label}</strong>
                        <Badge tone="neutral">
                          {tp("common.tokenCount", section.tokens)}
                        </Badge>
                        <Badge tone="info">
                          {t("context.section.score", {
                            score: section.score.toFixed(2),
                          })}
                        </Badge>
                        {section.truncated ? (
                          <Badge tone="warn">{t("common.truncated")}</Badge>
                        ) : null}
                        {section.channels.map((channel) => (
                          <Badge key={channel} tone="neutral">
                            {channel}
                          </Badge>
                        ))}
                      </div>
                      <div className="section-content">
                        {section.content}
                        {section.truncated ? (
                          <span className="muted"> …</span>
                        ) : null}
                      </div>
                      {section.memory_id ?? section.document_id ? (
                        <div className="mono-small">
                          {section.memory_id
                            ? t("context.memoryRef", { id: section.memory_id })
                            : section.document_id
                              ? t("context.documentRef", {
                                  id: section.document_id,
                                })
                              : null}
                        </div>
                      ) : null}
                    </div>
                  ))}
                </div>
              )}
            </div>
          ) : null}
        </Card>
      ) : (
        <Card title={t("context.handoff.title")}>
          {building ? <Loading label={t("context.handoff.loading")} /> : null}
          {handoffError ? <ErrorBanner message={handoffError} /> : null}
          {!building && !handoffError && !handoff ? (
            <EmptyState
              title={t("context.handoff.emptyTitle")}
              description={t("context.handoff.emptyDescription")}
            />
          ) : null}
          {handoff ? (
            <div className="stack">
              <TokenMeter
                used={handoff.tokens_used}
                budget={handoff.token_budget}
              />
              <div className="pill-row">
                <Badge tone="neutral">{handoff.task}</Badge>
                <Badge tone="info">
                  {t("context.handoff.omitted", {
                    count: handoff.omitted_items,
                  })}
                </Badge>
              </div>
              <dl className="kv">
                <dt>{t("context.handoff.goal")}</dt>
                <dd>{handoff.goal ?? t("context.handoff.noGoal")}</dd>
                <dt>{t("context.handoff.constraints")}</dt>
                <dd>
                  {handoff.constraints.length ? (
                    <ul>
                      {handoff.constraints.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ul>
                  ) : (
                    t("common.none")
                  )}
                </dd>
                <dt>{t("context.handoff.decisions")}</dt>
                <dd>
                  {handoff.decisions.length ? (
                    <ul>
                      {handoff.decisions.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ul>
                  ) : (
                    t("common.none")
                  )}
                </dd>
                <dt>{t("context.handoff.openQuestions")}</dt>
                <dd>
                  {handoff.open_questions.length ? (
                    <ul>
                      {handoff.open_questions.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ul>
                  ) : (
                    t("common.none")
                  )}
                </dd>
                <dt>{t("context.handoff.nextSteps")}</dt>
                <dd>
                  {handoff.next_steps.length ? (
                    <ol>
                      {handoff.next_steps.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ol>
                  ) : (
                    t("common.none")
                  )}
                </dd>
              </dl>
              <h3>{t("common.evidence")}</h3>
              {handoff.evidence.length === 0 ? (
                <EmptyState title={t("context.handoff.noEvidence")} />
              ) : (
                <div className="list">
                  {handoff.evidence.map((item) => (
                    <div className="section-block" key={item.memory_id}>
                      <div className="section-head">
                        <Badge tone="info">{item.kind}</Badge>
                        <Badge tone="neutral">
                          {t("context.section.score", {
                            score: item.score.toFixed(2),
                          })}
                        </Badge>
                        {item.source_document_id ? (
                          <span className="mono-small">
                            {t("context.evidence.doc", {
                              id: item.source_document_id,
                            })}
                          </span>
                        ) : null}
                      </div>
                      <div className="section-content">{item.content}</div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          ) : null}
        </Card>
      )}
    </>
  );
}

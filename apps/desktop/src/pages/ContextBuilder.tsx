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
  const percent = Math.min(
    100,
    Math.round((used / Math.max(budget, 1)) * 100),
  );
  return (
    <div className="stack">
      <div className="pill-row">
        <span className="mono">
          {used} / {budget} tokens
        </span>
        <Badge tone={percent >= 100 ? "warn" : "good"}>{percent}%</Badge>
      </div>
      <div
        className="token-meter"
        role="meter"
        aria-label="Token budget used"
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
        title="Context Builder"
        subtitle="Preview budgeted context and handoff packages."
      />

      <Card>
        <Field label="Task">
          <textarea
            value={task}
            onChange={(event) => setTask(event.target.value)}
            placeholder="What should the context be assembled for?"
          />
        </Field>
        <div className="tabs" role="tablist" aria-label="Context output">
          <button
            type="button"
            role="tab"
            aria-selected={tab === "context"}
            className={`tab${tab === "context" ? " active" : ""}`}
            onClick={() => setTab("context")}
          >
            Context
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "handoff"}
            className={`tab${tab === "handoff" ? " active" : ""}`}
            onClick={() => setTab("handoff")}
          >
            Handoff
          </button>
        </div>

        {tab === "context" ? (
          <form className="stack" onSubmit={assemble}>
            <div className="filter-row">
              <Field label="Profile">
                <select
                  value={profile}
                  onChange={(event) => setProfile(event.target.value as Profile)}
                >
                  {PROFILES.map((value) => (
                    <option key={value} value={value}>
                      {value}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="Token budget" hint="Empty = profile default">
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={budget}
                  onChange={(event) => setBudget(event.target.value)}
                  placeholder="auto"
                />
              </Field>
              <Field label="Max memories" hint="Empty = profile default">
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={maxMemories}
                  onChange={(event) => setMaxMemories(event.target.value)}
                  placeholder="auto"
                />
              </Field>
              <label className="checkbox-row">
                <input
                  type="checkbox"
                  checked={includeSources}
                  onChange={(event) => setIncludeSources(event.target.checked)}
                />
                Include sources
              </label>
            </div>
            <div className="pill-row">
              <Button type="submit" disabled={assembling || !task.trim()}>
                {assembling ? "Assembling…" : "Assemble context"}
              </Button>
            </div>
          </form>
        ) : (
          <form className="stack" onSubmit={buildHandoff}>
            <div className="filter-row">
              <Field label="Token budget">
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={handoffBudget}
                  onChange={(event) => setHandoffBudget(event.target.value)}
                />
              </Field>
              <Field label="Max items">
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
                {building ? "Building…" : "Build handoff"}
              </Button>
            </div>
          </form>
        )}
      </Card>

      {tab === "context" ? (
        <Card title="Assembled context">
          {assembling ? <Loading label="Assembling context…" /> : null}
          {contextError ? <ErrorBanner message={contextError} /> : null}
          {!assembling && !contextError && !context ? (
            <EmptyState
              title="Nothing assembled yet"
              description="Describe a task and assemble to preview the context."
            />
          ) : null}
          {context ? (
            <div className="stack">
              <TokenMeter
                used={context.tokens_used}
                budget={context.token_budget}
              />
              <div className="pill-row">
                <Badge tone="info">profile {context.profile}</Badge>
                <Badge tone="neutral">tokenizer {context.tokenizer}</Badge>
                <Badge tone={context.exact_tokens ? "good" : "warn"}>
                  {context.exact_tokens ? "exact tokens" : "estimated tokens"}
                </Badge>
                {context.progressive_expanded ? (
                  <Badge tone="info">progressive</Badge>
                ) : null}
                {context.graph_expanded ? (
                  <Badge tone="info">graph expanded</Badge>
                ) : null}
              </div>
              <div className="stat-strip">
                <div className="stat-chip">
                  <span className="stat-value">
                    {context.memories_considered}
                  </span>
                  <span className="stat-label">Considered</span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.memories_included}</span>
                  <span className="stat-label">Included</span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.memories_dropped}</span>
                  <span className="stat-label">Dropped</span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.sources_included}</span>
                  <span className="stat-label">Sources</span>
                </div>
                <div className="stat-chip">
                  <span className="stat-value">{context.duplicates_removed}</span>
                  <span className="stat-label">Duplicates</span>
                </div>
              </div>
              {context.sections.length === 0 ? (
                <EmptyState
                  title="No sections"
                  description="Nothing matched this task within the budget."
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
                        <Badge tone="neutral">{section.tokens} tokens</Badge>
                        <Badge tone="info">score {section.score.toFixed(2)}</Badge>
                        {section.truncated ? (
                          <Badge tone="warn">truncated</Badge>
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
                            ? `memory ${section.memory_id}`
                            : `document ${section.document_id}`}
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
        <Card title="Handoff package">
          {building ? <Loading label="Building handoff…" /> : null}
          {handoffError ? <ErrorBanner message={handoffError} /> : null}
          {!building && !handoffError && !handoff ? (
            <EmptyState
              title="No handoff yet"
              description="Build a handoff to capture goal, decisions and next steps."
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
                <Badge tone="info">{handoff.omitted_items} omitted</Badge>
              </div>
              <dl className="kv">
                <dt>Goal</dt>
                <dd>{handoff.goal ?? "No goal extracted"}</dd>
                <dt>Constraints</dt>
                <dd>
                  {handoff.constraints.length ? (
                    <ul>
                      {handoff.constraints.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ul>
                  ) : (
                    "None"
                  )}
                </dd>
                <dt>Decisions</dt>
                <dd>
                  {handoff.decisions.length ? (
                    <ul>
                      {handoff.decisions.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ul>
                  ) : (
                    "None"
                  )}
                </dd>
                <dt>Open questions</dt>
                <dd>
                  {handoff.open_questions.length ? (
                    <ul>
                      {handoff.open_questions.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ul>
                  ) : (
                    "None"
                  )}
                </dd>
                <dt>Next steps</dt>
                <dd>
                  {handoff.next_steps.length ? (
                    <ol>
                      {handoff.next_steps.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ol>
                  ) : (
                    "None"
                  )}
                </dd>
              </dl>
              <h3>Evidence</h3>
              {handoff.evidence.length === 0 ? (
                <EmptyState title="No evidence" />
              ) : (
                <div className="list">
                  {handoff.evidence.map((item) => (
                    <div className="section-block" key={item.memory_id}>
                      <div className="section-head">
                        <Badge tone="info">{item.kind}</Badge>
                        <Badge tone="neutral">
                          score {item.score.toFixed(2)}
                        </Badge>
                        {item.source_document_id ? (
                          <span className="mono-small">
                            doc {item.source_document_id}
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

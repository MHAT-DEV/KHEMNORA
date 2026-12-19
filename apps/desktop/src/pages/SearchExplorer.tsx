import { useState, type FormEvent } from "react";
import { api } from "../api";
import type { MemoryKind, RetrievalResult, SearchArgs, VerificationStatus } from "../types";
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
import { formatDate, shortId } from "../components/format";
import { ScoreBar } from "../components/ScoreBar";
import { TagList } from "../components/TagInput";
import { kindTone, verificationTone } from "../components/tone";

const KINDS: MemoryKind[] = [
  "episodic",
  "semantic",
  "procedural",
  "working",
  "project",
  "strategic",
];

const VERIFICATIONS: VerificationStatus[] = [
  "unverified",
  "verified",
  "user_provided",
  "ai_generated",
  "inference",
  "conflicting",
  "outdated",
];

export default function SearchExplorer() {
  const [text, setText] = useState("");
  const [kind, setKind] = useState<MemoryKind | "">("");
  const [verification, setVerification] = useState<VerificationStatus | "">("");
  const [tag, setTag] = useState("");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [graphExpand, setGraphExpand] = useState(true);
  const [adaptive, setAdaptive] = useState(true);
  const [rerank, setRerank] = useState(true);
  const [includeSources, setIncludeSources] = useState(true);
  const [limit, setLimit] = useState("10");

  const [result, setResult] = useState<RetrievalResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleSearch(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setLoading(true);
    setError(null);
    const parsedLimit = Number(limit);
    const safeLimit =
      Number.isFinite(parsedLimit) && parsedLimit > 0
        ? Math.min(50, Math.round(parsedLimit))
        : 10;
    const args: SearchArgs = {
      text: text.trim() || null,
      kind: kind || null,
      verification: verification || null,
      tag: tag.trim() || null,
      entityId: null,
      cue: null,
      validAt: null,
      includeArchived,
      graphExpand,
      adaptive,
      includeSources,
      rerank,
      limit: safeLimit,
    };
    try {
      setResult(await api.search(args));
    } catch (searchError) {
      setResult(null);
      setError(String(searchError));
    } finally {
      setLoading(false);
    }
  }

  function reset() {
    setText("");
    setKind("");
    setVerification("");
    setTag("");
    setIncludeArchived(false);
    setGraphExpand(true);
    setAdaptive(true);
    setRerank(true);
    setIncludeSources(true);
    setLimit("10");
    setResult(null);
    setError(null);
  }

  return (
    <>
      <PageHeader
        title="Search"
        subtitle="Hybrid retrieval with filters, graph expansion and reranking."
        actions={
          <Button variant="ghost" onClick={reset} disabled={loading}>
            Reset
          </Button>
        }
      />

      <Card title="Query">
        <form className="form-grid" onSubmit={handleSearch}>
          <Field label="Text query">
            <input
              value={text}
              placeholder="Search memories…"
              onChange={(event) => setText(event.target.value)}
            />
          </Field>
          <div className="toolbar">
            <Field label="Kind">
              <select
                value={kind}
                onChange={(event) => setKind(event.target.value as MemoryKind | "")}
              >
                <option value="">Any kind</option>
                {KINDS.map((item) => (
                  <option key={item} value={item}>
                    {item}
                  </option>
                ))}
              </select>
            </Field>
            <Field label="Verification">
              <select
                value={verification}
                onChange={(event) =>
                  setVerification(event.target.value as VerificationStatus | "")
                }
              >
                <option value="">Any status</option>
                {VERIFICATIONS.map((item) => (
                  <option key={item} value={item}>
                    {item}
                  </option>
                ))}
              </select>
            </Field>
            <Field label="Tag">
              <input value={tag} onChange={(event) => setTag(event.target.value)} />
            </Field>
            <Field label="Limit">
              <input
                type="number"
                min={1}
                max={50}
                value={limit}
                onChange={(event) => setLimit(event.target.value)}
              />
            </Field>
          </div>
          <div className="check-row">
            <label className="check">
              <input
                type="checkbox"
                checked={includeArchived}
                onChange={(event) => setIncludeArchived(event.target.checked)}
              />
              Include archived
            </label>
            <label className="check">
              <input
                type="checkbox"
                checked={graphExpand}
                onChange={(event) => setGraphExpand(event.target.checked)}
              />
              Graph expand
            </label>
            <label className="check">
              <input
                type="checkbox"
                checked={adaptive}
                onChange={(event) => setAdaptive(event.target.checked)}
              />
              Adaptive
            </label>
            <label className="check">
              <input
                type="checkbox"
                checked={rerank}
                onChange={(event) => setRerank(event.target.checked)}
              />
              Rerank
            </label>
            <label className="check">
              <input
                type="checkbox"
                checked={includeSources}
                onChange={(event) => setIncludeSources(event.target.checked)}
              />
              Include sources
            </label>
          </div>
          <div className="row-actions">
            <Button type="submit" disabled={loading}>
              {loading ? "Searching…" : "Search"}
            </Button>
          </div>
        </form>
      </Card>

      {error ? <ErrorBanner message={error} /> : null}
      {loading ? <Loading label="Running hybrid retrieval…" /> : null}

      {result ? (
        <>
          <div className="result-summary">
            <Badge tone="info">{result.hits.length} hits</Badge>
            <Badge>{result.candidate_count} candidates</Badge>
            {result.adaptive_expanded ? <Badge tone="warn">adaptive expanded</Badge> : null}
            {result.expanded_entities.length > 0 ? (
              <span className="graph-entities">
                <span className="muted">graph:</span>
                <TagList tags={result.expanded_entities} />
              </span>
            ) : null}
          </div>

          {result.hits.length === 0 ? (
            <EmptyState
              title="No matches"
              description="Try a broader query, clear filters, or enable graph expansion."
            />
          ) : (
            <div className="list">
              {result.hits.map((hit) => (
                <article className="hit" key={hit.memory.id}>
                  <div className="hit-head">
                    <div className="badge-row">
                      <Badge tone={kindTone(hit.memory.kind)}>{hit.memory.kind}</Badge>
                      <Badge tone={verificationTone(hit.memory.verification)}>
                        {hit.memory.verification}
                      </Badge>
                      {hit.memory.archived_at ? <Badge tone="warn">archived</Badge> : null}
                      {hit.channels.map((channel) => (
                        <Badge key={channel} tone="info">
                          {channel}
                        </Badge>
                      ))}
                    </div>
                    <span className="mono hit-score">{hit.score.toFixed(3)}</span>
                  </div>

                  {hit.memory.abstraction ? (
                    <h3 className="hit-abstraction">{hit.memory.abstraction}</h3>
                  ) : null}
                  <p className="snippet hit-content">{hit.memory.content}</p>

                  <div className="hit-metrics">
                    <ScoreBar label="Score" value={hit.score} max={Math.max(1, hit.score)} />
                    {hit.vector_similarity !== null ? (
                      <ScoreBar label="Vector" value={hit.vector_similarity} />
                    ) : null}
                    {hit.graph_score !== null ? (
                      <ScoreBar
                        label="Graph"
                        value={hit.graph_score}
                        max={Math.max(1, hit.graph_score)}
                      />
                    ) : null}
                  </div>

                  <div className="hit-meta muted small">
                    <span>id {shortId(hit.memory.id)}</span>
                    {hit.fts_rank !== null ? <span>fts rank {hit.fts_rank.toFixed(2)}</span> : null}
                    <span>updated {formatDate(hit.memory.updated_at)}</span>
                  </div>

                  {hit.memory.tags.length > 0 ? <TagList tags={hit.memory.tags} /> : null}

                  {hit.sources.length > 0 ? (
                    <div className="hit-sources">
                      <h4 className="section-title">Source evidence</h4>
                      {hit.sources.map((source) => (
                        <div className="hit-source" key={source.id}>
                          <div className="muted mono small">
                            {source.document_id ? shortId(source.document_id) : "no document"}
                            {source.locator ? ` · ${source.locator}` : ""}
                          </div>
                          {source.quote ? (
                            <blockquote className="quote">{source.quote}</blockquote>
                          ) : null}
                        </div>
                      ))}
                    </div>
                  ) : null}
                </article>
              ))}
            </div>
          )}
        </>
      ) : null}
    </>
  );
}

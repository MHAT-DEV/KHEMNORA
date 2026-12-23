import { useCallback, useEffect, useState, type FormEvent } from "react";
import { api } from "../api";
import { useEventVersion } from "../events";
import type {
  MemoryKind,
  RetrievalResult,
  SearchArgs,
  SearchMode,
  VerificationStatus,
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
import { shortId } from "../components/format";
import { ModelRecommendations } from "../components/ModelRecommendations";
import { ScoreBar } from "../components/ScoreBar";
import { TagList } from "../components/TagInput";
import { kindTone, verificationTone } from "../components/tone";
import { useI18n } from "../i18n";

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
  const { t, tp, date } = useI18n();
  const [text, setText] = useState("");
  const [mode, setMode] = useState<SearchMode>("hybrid");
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
  // Contextual model hint: only on this feature, never at startup.
  const [modelReady, setModelReady] = useState<boolean | null>(null);
  const [modelDialogOpen, setModelDialogOpen] = useState(false);

  const checkModel = useCallback(async () => {
    try {
      const info = await api.embeddingInfo();
      setModelReady(info.installed || info.status.provider !== "hashing");
    } catch {
      setModelReady(null);
    }
  }, []);

  useEffect(() => {
    void checkModel();
  }, [checkModel]);
  const [lastArgs, setLastArgs] = useState<SearchArgs | null>(null);
  const [resultVersion, setResultVersion] = useState(0);
  const version = useEventVersion({
    resources: ["vault", "memory", "document", "index"],
  });
  const stale = result !== null && version !== resultVersion;

  async function runSearch(args: SearchArgs) {
    setLoading(true);
    setError(null);
    try {
      setResult(await api.search(args));
      setLastArgs(args);
      setResultVersion(version);
    } catch (searchError) {
      setResult(null);
      setError(String(searchError));
    } finally {
      setLoading(false);
    }
  }

  async function handleSearch(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const parsedLimit = Number(limit);
    const safeLimit =
      Number.isFinite(parsedLimit) && parsedLimit > 0
        ? Math.min(50, Math.round(parsedLimit))
        : 10;
    await runSearch({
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
      mode,
    });
  }

  function reset() {
    setText("");
    setMode("hybrid");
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
        title={t("search.title")}
        subtitle={t("search.subtitle")}
        actions={
          <Button variant="ghost" onClick={reset} disabled={loading}>
            {t("common.reset")}
          </Button>
        }
      />

      {modelReady === false ? (
        <div className="notice">
          <span>{t("models.searchNotice")}</span>
          <Button variant="ghost" onClick={() => setModelDialogOpen(true)}>
            {t("models.find")}
          </Button>
        </div>
      ) : null}

      <Card title={t("search.queryTitle")}>
        <form className="form-grid" onSubmit={handleSearch}>
          <Field label={t("search.textQuery")}>
            <input
              value={text}
              placeholder={t("search.textPlaceholder")}
              onChange={(event) => setText(event.target.value)}
            />
          </Field>
          <div className="toolbar">
            <Field label={t("search.mode")}>
              <select
                value={mode}
                onChange={(event) => setMode(event.target.value as SearchMode)}
              >
                <option value="hybrid">{t("search.mode.hybrid")}</option>
                <option value="lexical">{t("search.mode.lexical")}</option>
                <option value="semantic">{t("search.mode.semantic")}</option>
              </select>
            </Field>
            <Field label={t("common.kind")}>
              <select
                value={kind}
                onChange={(event) => setKind(event.target.value as MemoryKind | "")}
              >
                <option value="">{t("search.anyKind")}</option>
                {KINDS.map((item) => (
                  <option key={item} value={item}>
                    {t(`memoryKind.${item}`)}
                  </option>
                ))}
              </select>
            </Field>
            <Field label={t("common.verification")}>
              <select
                value={verification}
                onChange={(event) =>
                  setVerification(event.target.value as VerificationStatus | "")
                }
              >
                <option value="">{t("common.anyStatus")}</option>
                {VERIFICATIONS.map((item) => (
                  <option key={item} value={item}>
                    {t(`verification.${item}`)}
                  </option>
                ))}
              </select>
            </Field>
            <Field label={t("common.tag")}>
              <input value={tag} onChange={(event) => setTag(event.target.value)} />
            </Field>
            <label className="check">
              <input
                type="checkbox"
                checked={includeArchived}
                onChange={(event) => setIncludeArchived(event.target.checked)}
              />
              {t("common.includeArchived")}
            </label>
          </div>
          <details className="disclosure">
            <summary>{t("common.moreOptions")}</summary>
            <div className="filter-row">
              <Field label={t("common.limit")}>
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
                  checked={graphExpand}
                  onChange={(event) => setGraphExpand(event.target.checked)}
                />
                {t("search.graphExpand")}
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={adaptive}
                  onChange={(event) => setAdaptive(event.target.checked)}
                />
                {t("search.adaptive")}
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={rerank}
                  onChange={(event) => setRerank(event.target.checked)}
                />
                {t("search.rerank")}
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={includeSources}
                  onChange={(event) => setIncludeSources(event.target.checked)}
                />
                {t("search.includeSources")}
              </label>
            </div>
          </details>
          <div className="row-actions">
            <Button type="submit" disabled={loading}>
              {loading ? t("common.searching") : t("common.search")}
            </Button>
          </div>
        </form>
      </Card>

      {error ? <ErrorBanner message={error} /> : null}
      {loading ? <Loading label={t("search.running")} /> : null}

      {stale && lastArgs ? (
        <div className="inline-warning" role="status">
          <span>{t("search.staleResults")}</span>
          <div className="push-right">
            <Button
              variant="ghost"
              onClick={() => void runSearch(lastArgs)}
              disabled={loading}
            >
              {t("search.runAgain")}
            </Button>
          </div>
        </div>
      ) : null}

      {result ? (
        <>
          <div className="result-summary">
            <Badge tone="info">{tp("common.hitCount", result.hits.length)}</Badge>
            <Badge>{tp("common.candidateCount", result.candidate_count)}</Badge>
            {result.adaptive_expanded ? (
              <Badge tone="warn">{t("search.adaptiveExpanded")}</Badge>
            ) : null}
            {result.expanded_entities.length > 0 ? (
              <span className="graph-entities">
                <span className="muted">{t("search.graphEntities")}</span>
                <TagList tags={result.expanded_entities} />
              </span>
            ) : null}
          </div>

          {result.hits.length === 0 ? (
            <EmptyState
              title={t("search.emptyTitle")}
              description={t("search.emptyDescription")}
            />
          ) : (
            <div className="list">
              {result.hits.map((hit) => (
                <article className="hit" key={hit.memory.id}>
                  <div className="hit-head">
                    <div className="badge-row">
                      <Badge tone={kindTone(hit.memory.kind)}>
                        {t(`memoryKind.${hit.memory.kind}`)}
                      </Badge>
                      <Badge tone={verificationTone(hit.memory.verification)}>
                        {t(`verification.${hit.memory.verification}`)}
                      </Badge>
                      {hit.memory.archived_at ? (
                        <Badge tone="warn">{t("common.archived")}</Badge>
                      ) : null}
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
                    <ScoreBar
                      label={t("common.score")}
                      value={hit.score}
                      max={Math.max(1, hit.score)}
                    />
                    {hit.vector_similarity !== null ? (
                      <ScoreBar
                        label={t("common.vector")}
                        value={hit.vector_similarity}
                      />
                    ) : null}
                    {hit.graph_score !== null ? (
                      <ScoreBar
                        label={t("common.graph")}
                        value={hit.graph_score}
                        max={Math.max(1, hit.graph_score)}
                      />
                    ) : null}
                  </div>

                  <div className="hit-explanation">
                    <h4 className="section-title">{t("search.why")}</h4>
                    <ul className="small">
                      {hit.fts_rank !== null ? (
                        <li>
                          {t("search.whyLexical", {
                            rank: hit.fts_rank.toFixed(2),
                          })}
                        </li>
                      ) : null}
                      {hit.vector_similarity !== null ? (
                        <li>
                          {t("search.whySemantic", {
                            similarity: hit.vector_similarity.toFixed(3),
                          })}
                        </li>
                      ) : null}
                      {hit.entity_matches.length > 0 ? (
                        <li>
                          {t("search.whyEntities", {
                            entities: hit.entity_matches.join(", "),
                          })}
                        </li>
                      ) : null}
                      {hit.graph_score !== null ? (
                        <li>
                          {t("search.whyGraph", {
                            score: hit.graph_score.toFixed(2),
                          })}
                        </li>
                      ) : null}
                      {hit.memory.valid_from || hit.memory.valid_to ? (
                        <li>
                          {t("search.whyTemporal", {
                            range: `${
                              hit.memory.valid_from
                                ? date(hit.memory.valid_from)
                                : t("search.validityUnknown")
                            } – ${
                              hit.memory.valid_to
                                ? date(hit.memory.valid_to)
                                : t("search.validityOpen")
                            }`,
                          })}
                        </li>
                      ) : null}
                      {hit.sources.length > 0 ? (
                        <li>
                          {t("search.whyEvidence", {
                            count: hit.sources.length,
                          })}
                        </li>
                      ) : null}
                      <li>
                        {t("search.whyFused", { score: hit.score.toFixed(3) })}
                      </li>
                    </ul>
                  </div>

                  <div className="hit-meta muted small">
                    <span>{t("common.id")} {shortId(hit.memory.id)}</span>
                    {hit.fts_rank !== null ? (
                      <span>
                        {t("search.ftsRank", { rank: hit.fts_rank.toFixed(2) })}
                      </span>
                    ) : null}
                    <span>{t("search.updatedAt", { date: date(hit.memory.updated_at) })}</span>
                  </div>

                  {hit.memory.tags.length > 0 ? <TagList tags={hit.memory.tags} /> : null}

                  {hit.sources.length > 0 ? (
                    <div className="hit-sources">
                      <h4 className="section-title">{t("search.sourceEvidence")}</h4>
                      {hit.sources.map((source) => (
                        <div className="hit-source" key={source.id}>
                          <div className="muted mono small">
                            {source.document_id
                              ? shortId(source.document_id)
                              : t("search.noDocument")}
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

      <ModelRecommendations
        open={modelDialogOpen}
        feature="embedding"
        onClose={() => {
          setModelDialogOpen(false);
          void checkModel();
        }}
      />
    </>
  );
}

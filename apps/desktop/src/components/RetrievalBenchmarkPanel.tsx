import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type { EmbeddingInfo, RetrievalBenchmarkReport } from "../types";
import { Badge, Button, Card, ErrorBanner } from "./ui";

function percent(value: number): string {
  return `${(value * 100).toFixed(1)}%`;
}

/**
 * Honest multilingual retrieval status for the active embedder.
 *
 * The report carries the embedder identity and whether it is semantic, so a
 * hashing run can never be read as multilingual semantic evidence.
 */
export function RetrievalBenchmarkPanel() {
  const { t } = useI18n();
  const [info, setInfo] = useState<EmbeddingInfo | null>(null);
  const [report, setReport] = useState<RetrievalBenchmarkReport | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const runId = useRef(0);

  async function loadInfo(): Promise<void> {
    try {
      setInfo(await api.embeddingInfo());
    } catch (cause) {
      setError(String(cause));
    }
  }

  useEffect(() => {
    void loadInfo();
    // Load once; reindex actions reload explicitly.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function run(): Promise<void> {
    const id = ++runId.current;
    setRunning(true);
    setError(null);
    setReport(null);
    try {
      const next = await api.retrievalBenchmark("hybrid");
      if (runId.current === id) setReport(next);
    } catch (cause) {
      if (runId.current === id) setError(String(cause));
    } finally {
      if (runId.current === id) setRunning(false);
    }
  }

  async function rebuild(): Promise<void> {
    setError(null);
    try {
      await api.embeddingRebuild();
      await loadInfo();
    } catch (cause) {
      setError(String(cause));
    }
  }

  const status = info?.status;
  return (
    <Card title={t("benchmark.title")}>
      <p className="muted">{t("benchmark.subtitle")}</p>
      {status ? (
        <dl className="kv">
          <dt>{t("benchmark.embedder")}</dt>
          <dd>
            <Badge tone={status.provider === "neural" ? "good" : "neutral"}>
              {status.model || status.provider}
            </Badge>{" "}
            <span className="muted small">
              {status.provider} · {status.dimensions}d
            </span>
          </dd>
          <dt>{t("benchmark.indexing")}</dt>
          <dd className="muted small">
            {status.embedded}/{status.memories} · pending {status.pending} ·
            dirty {status.dirty}
          </dd>
        </dl>
      ) : null}
      {status?.model_changed ? (
        <div className="row-actions">
          <Badge tone="warn">{t("benchmark.modelChanged")}</Badge>
          <Button variant="ghost" onClick={() => void rebuild()}>
            {t("benchmark.rebuild")}
          </Button>
        </div>
      ) : null}
      <div className="row-actions">
        <Button onClick={() => void run()} disabled={running}>
          {running ? t("benchmark.running") : t("benchmark.run")}
        </Button>
      </div>
      {error ? <ErrorBanner message={error} /> : null}
      {report ? (
        <div className="detail-stack">
          <div className="row-actions">
            <Badge tone={report.embedding?.semantic ? "good" : "warn"}>
              {report.embedding
                ? report.embedding.semantic
                  ? t("benchmark.semantic")
                  : t("benchmark.lexicalOnly")
                : t("benchmark.group")}
            </Badge>
            <span className="muted small">
              {report.embedding?.model_id ?? "?"} ·{" "}
              {report.embedding?.dimensions ?? 0}d · {report.mode}
            </span>
          </div>
          <dl className="kv">
            <dt>{t("benchmark.recall")}</dt>
            <dd>{percent(report.overall.recall_at_10)}</dd>
            <dt>P@5</dt>
            <dd>{percent(report.overall.precision_at_5)}</dd>
            <dt>{t("benchmark.mrr")}</dt>
            <dd>{percent(report.overall.mrr)}</dd>
            <dt>{t("benchmark.ndcg")}</dt>
            <dd>{percent(report.overall.ndcg_at_10)}</dd>
            <dt>{t("benchmark.context")}</dt>
            <dd>{percent(report.overall.context_relevance)}</dd>
            <dt>{t("benchmark.latency")}</dt>
            <dd>{report.overall.mean_latency_ms.toFixed(2)} ms</dd>
            <dt>{t("benchmark.indexing")}</dt>
            <dd>{report.indexing_latency_ms.toFixed(1)} ms</dd>
            <dt>{t("benchmark.storage")}</dt>
            <dd>{report.embedding_storage_bytes} B</dd>
          </dl>
          <ul className="list">
            {Object.entries(report.by_language).map(([group, metrics]) => (
              <li key={group}>
                <strong>{group}</strong>{" "}
                <span className="muted small">
                  {t("benchmark.recall")} {percent(metrics.recall_at_10)} ·{" "}
                  {t("benchmark.mrr")} {percent(metrics.mrr)} ·{" "}
                  {t("benchmark.ndcg")} {percent(metrics.ndcg_at_10)} ·{" "}
                  {metrics.queries} q
                </span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </Card>
  );
}

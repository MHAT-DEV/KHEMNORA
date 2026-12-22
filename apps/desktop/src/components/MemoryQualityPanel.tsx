import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { useI18n, type MessageKey } from "../i18n";
import type {
  QualityDecisionStatus,
  QualityIssue,
  QualityScanReport,
} from "../types";
import { Badge, Button, Card, EmptyState, ErrorBanner, Loading } from "./ui";

function kindTone(kind: QualityIssue["kind"]): "good" | "warn" | "bad" | "neutral" {
  switch (kind) {
    case "contradiction":
      return "bad";
    case "duplicate":
    case "outdated":
      return "warn";
    case "near_duplicate":
    case "weak_provenance":
    case "uncertain":
      return "neutral";
    default:
      return "neutral";
  }
}

/**
 * Review duplicate, conflict, outdated and provenance issues.
 *
 * Decisions are stored next to the issue id and never modify memories. Editing
 * and merging stay in the ordinary memory views, which preserve revisions.
 */
export function MemoryQualityPanel({
  onOpenMemory,
}: {
  onOpenMemory?: (id: string) => void;
}) {
  const { t } = useI18n();
  const [report, setReport] = useState<QualityScanReport | null>(null);
  const [includeDecided, setIncludeDecided] = useState(false);
  const [loading, setLoading] = useState(true);
  const [busyIssue, setBusyIssue] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const scanId = useRef(0);

  const load = useCallback(async (showDecided: boolean) => {
    const id = ++scanId.current;
    setLoading(true);
    setError(null);
    try {
      const next = await api.qualityScan(undefined, undefined, showDecided);
      if (scanId.current === id) setReport(next);
    } catch (cause) {
      if (scanId.current === id) setError(String(cause));
    } finally {
      if (scanId.current === id) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  async function decide(
    issue: QualityIssue,
    status: QualityDecisionStatus,
  ): Promise<void> {
    setBusyIssue(issue.id);
    setError(null);
    try {
      await api.qualityDecide(issue.id, status);
      await load(includeDecided);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusyIssue(null);
    }
  }

  async function reopen(issue: QualityIssue): Promise<void> {
    setBusyIssue(issue.id);
    setError(null);
    try {
      await api.qualityReopen(issue.id);
      await load(includeDecided);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusyIssue(null);
    }
  }

  return (
    <Card title={t("quality.title")}>
      <p className="muted">{t("quality.subtitle")}</p>
      <div className="row-actions">
        <Button onClick={() => void load(includeDecided)} disabled={loading}>
          {loading ? t("quality.scanning") : t("quality.scan")}
        </Button>
        <label className="check">
          <input
            type="checkbox"
            checked={includeDecided}
            onChange={(event) => {
              const next = event.target.checked;
              setIncludeDecided(next);
              void load(next);
            }}
          />
          {t("quality.includeDecided")}
        </label>
        {report ? (
          <Badge tone={report.issues.length === 0 ? "good" : "warn"}>
            {t("quality.summary", { count: report.issues.length })}
          </Badge>
        ) : null}
      </div>
      {error ? (
        <>
          <ErrorBanner message={error} />
          <p className="muted small">{t("quality.recovery")}</p>
        </>
      ) : null}
      {loading && !report ? <Loading label={t("quality.scanning")} /> : null}
      {report && report.issues.length === 0 ? (
        <EmptyState title={t("quality.empty")} />
      ) : null}
      {report && report.issues.length > 0 ? (
        <ul className="list">
          {report.issues.map((issue) => (
            <li key={issue.id}>
              <div className="row-actions">
                <Badge tone={kindTone(issue.kind)}>
                  {t(`quality.kind.${issue.kind}` as MessageKey)}
                </Badge>
                <Badge tone={issue.certainty === "definite" ? "warn" : "neutral"}>
                  {issue.certainty === "definite"
                    ? t("quality.definite")
                    : t("quality.candidate")}
                </Badge>
                <span className="muted small">
                  {t("quality.confidence", {
                    value: issue.confidence.toFixed(2),
                  })}
                </span>
              </div>
              <p>{issue.title}</p>
              <p className="muted small">{issue.explanation}</p>
              {issue.memoryIds.length > 0 ? (
                <div className="row-actions">
                  <span className="muted small">{t("quality.memories")}:</span>
                  {issue.memoryIds.map((id) =>
                    onOpenMemory ? (
                      <Button
                        key={id}
                        variant="ghost"
                        onClick={() => onOpenMemory(id)}
                      >
                        {t("quality.openMemory")} {id.slice(0, 8)}
                      </Button>
                    ) : (
                      <code key={id}>{id}</code>
                    ),
                  )}
                </div>
              ) : null}
              {issue.evidence.length > 0 ? (
                <details>
                  <summary>{t("quality.evidence")}</summary>
                  <ul className="list">
                    {issue.evidence.map((line, index) => (
                      <li key={`${issue.id}-${index}`} className="muted small">
                        {line}
                      </li>
                    ))}
                  </ul>
                </details>
              ) : null}
              <div className="row-actions">
                {issue.decision ? (
                  <>
                    <Badge
                      tone={issue.decision.status === "resolved" ? "good" : "neutral"}
                    >
                      {issue.decision.status === "resolved"
                        ? t("quality.resolved")
                        : t("quality.dismissed")}
                    </Badge>
                    <Button
                      variant="ghost"
                      disabled={busyIssue === issue.id}
                      onClick={() => void reopen(issue)}
                    >
                      {t("quality.reopen")}
                    </Button>
                  </>
                ) : (
                  <>
                    <Button
                      variant="ghost"
                      disabled={busyIssue === issue.id}
                      onClick={() => void decide(issue, "dismissed")}
                    >
                      {t("quality.dismiss")}
                    </Button>
                    <Button
                      disabled={busyIssue === issue.id}
                      onClick={() => void decide(issue, "resolved")}
                    >
                      {t("quality.resolve")}
                    </Button>
                  </>
                )}
              </div>
            </li>
          ))}
        </ul>
      ) : null}
      {report?.bounded ? <p className="muted small">{t("quality.bounded")}</p> : null}
    </Card>
  );
}

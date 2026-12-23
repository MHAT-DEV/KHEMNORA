import { useEffect, useState } from "react";
import { api } from "../api";
import { useI18n, type MessageKey } from "../i18n";
import type { RelatedKnowledgeReport } from "../types";
import { MemoryCollectionSummary } from "./MemoryCollectionSummary";
import { RelatedKnowledgeList } from "./RelatedKnowledgeList";
import { Badge, Button, ErrorBanner, Loading } from "./ui";

const PAGE_SIZE = 20;

/**
 * Related memories for one record, fetched on demand.
 *
 * Deterministic and read-only: the classification comes from stored text,
 * entities, tags and claims. Summarizing the group is a separate explicit
 * action that reuses the collection-summary review dialog.
 */
export function RelatedKnowledgePanel({
  memoryId,
  onOpenMemory,
}: {
  memoryId: string;
  onOpenMemory?: (id: string) => void;
}) {
  const { t } = useI18n();
  const [report, setReport] = useState<RelatedKnowledgeReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [moreBusy, setMoreBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setReport(null);
    setError(null);
    setLoading(true);
    api
      .qualityRelatedMemories(memoryId, PAGE_SIZE, 0)
      .then((next) => {
        if (live) setReport(next);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      })
      .finally(() => {
        if (live) setLoading(false);
      });
    return () => {
      live = false;
    };
  }, [memoryId]);

  async function loadMore(): Promise<void> {
    if (!report) return;
    setMoreBusy(true);
    setError(null);
    try {
      const next = await api.qualityRelatedMemories(
        memoryId,
        PAGE_SIZE,
        report.nextOffset ?? report.rows.length,
        report.snapshot,
      );
      if (next.changed) {
        // The ranked list moved between requests: restart instead of appending
        // a page that could duplicate or skip rows.
        setReport(await api.qualityRelatedMemories(memoryId, PAGE_SIZE, 0));
        setError(t("quality.relatedChanged"));
        return;
      }
      setReport({ ...next, rows: [...report.rows, ...next.rows] });
    } catch (cause) {
      setError(String(cause));
    } finally {
      setMoreBusy(false);
    }
  }

  const rows = report?.rows ?? [];
  const canShowMore = report ? (report.nextOffset ?? null) !== null : false;

  return (
    <details>
      <summary>{t("quality.relatedKnowledge")}</summary>
      <div className="stack-tight">
        {loading ? <Loading label={t("quality.relatedLoading")} /> : null}
        {error ? <ErrorBanner message={error} /> : null}
        {report ? (
          <>
            <RelatedKnowledgeList rows={rows} onOpenMemory={onOpenMemory} />
            {report.digest.statements.length > 0 ? (
              <details>
                <summary>{t("quality.digest")}</summary>
                <ul className="list">
                  {report.digest.statements.map((row, index) => (
                    <li key={index} className="muted small">
                      <Badge
                        tone={
                          row.evidence === "direct"
                            ? "good"
                            : row.evidence === "inferred"
                              ? "neutral"
                              : row.evidence === "uncertain"
                                ? "warn"
                                : "bad"
                        }
                      >
                        {t(`quality.digest.${row.evidence}` as MessageKey)}
                      </Badge>{" "}
                      {row.text}
                      {row.sourceIds.length > 0
                        ? ` (${row.sourceIds
                            .map((id) => id.slice(0, 8))
                            .join(", ")})`
                        : ""}
                    </li>
                  ))}
                </ul>
                {report.digest.gaps.length > 0 ? (
                  <p className="muted small">
                    {t("quality.digestGaps")}: {report.digest.gaps.join("; ")}
                  </p>
                ) : null}
              </details>
            ) : null}
            {report.bounded ? (
              <p className="muted small">
                {t("quality.relatedBounded", {
                  scanned: String(report.scanned),
                })}{" "}
                {t("quality.relatedCoverage", {
                  scanned: String(report.scanned),
                  available: String(report.available ?? report.scanned),
                  omitted: String(report.omitted ?? 0),
                  limit: String(report.scanLimit ?? report.scanned),
                })}
              </p>
            ) : null}
            {canShowMore ? (
              <Button variant="ghost" disabled={moreBusy} onClick={() => void loadMore()}>
                {moreBusy
                  ? t("quality.relatedLoading")
                  : t("quality.showMoreRelated")}
              </Button>
            ) : null}
            <MemoryCollectionSummary memoryIds={[memoryId, ...rows.map((row) => row.memoryId)]} />
          </>
        ) : null}
      </div>
    </details>
  );
}

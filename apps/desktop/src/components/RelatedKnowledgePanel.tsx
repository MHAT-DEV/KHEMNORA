import { useEffect, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type { RelatedKnowledge } from "../types";
import { MemoryCollectionSummary } from "./MemoryCollectionSummary";
import { RelatedKnowledgeList } from "./RelatedKnowledgeList";
import { ErrorBanner, Loading } from "./ui";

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
  const [rows, setRows] = useState<RelatedKnowledge[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setRows(null);
    setError(null);
    setLoading(true);
    api
      .qualityRelatedMemories(memoryId, 20)
      .then((next) => {
        if (live) setRows(next);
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

  return (
    <details>
      <summary>{t("quality.relatedKnowledge")}</summary>
      <div className="stack-tight">
        {loading ? <Loading label={t("quality.relatedLoading")} /> : null}
        {error ? <ErrorBanner message={error} /> : null}
        {rows ? (
          <>
            <RelatedKnowledgeList rows={rows} onOpenMemory={onOpenMemory} />
            <MemoryCollectionSummary
              memoryIds={[memoryId, ...rows.map((row) => row.memoryId)]}
            />
          </>
        ) : null}
      </div>
    </details>
  );
}

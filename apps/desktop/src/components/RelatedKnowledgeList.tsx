import { useI18n, type MessageKey } from "../i18n";
import type { RelatedKnowledge, RelatedKnowledgeKind } from "../types";
import { Badge, Button } from "./ui";

export function relatedTone(
  relation: RelatedKnowledgeKind,
): "good" | "warn" | "bad" | "neutral" {
  switch (relation) {
    case "possible_conflict":
      return "bad";
    case "possible_supersession":
    case "same_fact":
    case "overlapping":
      return "warn";
    case "complementary":
      return "good";
    default:
      return "neutral";
  }
}

/**
 * Read-only related-memory rows. The caller owns fetching and any summary;
 * this only presents the relation, its evidence and navigation actions.
 */
export function RelatedKnowledgeList({
  rows,
  onOpenMemory,
  onExplore,
}: {
  rows: RelatedKnowledge[];
  onOpenMemory?: (id: string) => void;
  onExplore?: (id: string) => void;
}) {
  const { t } = useI18n();
  if (rows.length === 0) {
    return <p className="muted small">{t("quality.noRelated")}</p>;
  }
  return (
    <ul className="list">
      {rows.map((row) => (
        <li key={row.memoryId}>
          <div className="row-actions">
            <Badge tone={relatedTone(row.relation)}>
              {t(`quality.related.${row.relation}` as MessageKey)}
            </Badge>
            <Badge tone="neutral">{row.kind}</Badge>
            <span className="muted small">
              {t("quality.confidence", { value: row.confidence.toFixed(2) })}
            </span>
            {onOpenMemory ? (
              <Button variant="ghost" onClick={() => onOpenMemory(row.memoryId)}>
                {t("quality.openMemory")} {row.memoryId.slice(0, 8)}
              </Button>
            ) : (
              <code>{row.memoryId.slice(0, 8)}</code>
            )}
            {onExplore ? (
              <Button variant="ghost" onClick={() => onExplore(row.memoryId)}>
                {t("quality.exploreRelated")}
              </Button>
            ) : null}
          </div>
          <p className="muted small">{row.excerpt}</p>
          {row.evidence.length > 0 ? (
            <details>
              <summary>{t("quality.evidence")}</summary>
              <ul className="list">
                {row.evidence.map((line, index) => (
                  <li key={`${row.memoryId}-${index}`} className="muted small">
                    {line}
                  </li>
                ))}
              </ul>
            </details>
          ) : null}
        </li>
      ))}
    </ul>
  );
}

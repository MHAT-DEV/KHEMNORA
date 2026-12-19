import { Button } from "./ui";
import { useI18n } from "../i18n";

export function Pagination({
  offset,
  limit,
  count,
  hasMore,
  onPrev,
  onNext,
  disabled = false,
}: {
  offset: number;
  limit: number;
  count: number;
  hasMore: boolean;
  onPrev: () => void;
  onNext: () => void;
  disabled?: boolean;
}) {
  const { t } = useI18n();
  const page = Math.floor(offset / limit) + 1;
  const first = count === 0 ? 0 : offset + 1;
  const last = offset + count;

  return (
    <div className="pagination">
      <span className="muted">
        {count === 0
          ? t("common.noResults")
          : t("common.page", { page, first, last })}
      </span>
      <div className="pagination-actions">
        <Button variant="ghost" onClick={onPrev} disabled={disabled || offset === 0}>
          {t("common.previous")}
        </Button>
        <Button variant="ghost" onClick={onNext} disabled={disabled || !hasMore}>
          {t("common.next")}
        </Button>
      </div>
    </div>
  );
}

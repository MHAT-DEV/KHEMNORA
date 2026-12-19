import { Button } from "./ui";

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
  const page = Math.floor(offset / limit) + 1;
  const first = count === 0 ? 0 : offset + 1;
  const last = offset + count;

  return (
    <div className="pagination">
      <span className="muted">{count === 0 ? "No results" : `Page ${page} · ${first}–${last}`}</span>
      <div className="pagination-actions">
        <Button variant="ghost" onClick={onPrev} disabled={disabled || offset === 0}>
          Previous
        </Button>
        <Button variant="ghost" onClick={onNext} disabled={disabled || !hasMore}>
          Next
        </Button>
      </div>
    </div>
  );
}

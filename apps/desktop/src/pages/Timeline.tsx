import { useEffect, useMemo, useState } from "react";
import { api } from "../api";
import type { Memory } from "../types";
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

const PAGE_SIZES = [10, 20, 50];

type BadgeTone = "neutral" | "good" | "warn" | "bad" | "info";

function kindTone(kind: Memory["kind"]): BadgeTone {
  switch (kind) {
    case "episodic":
      return "info";
    case "semantic":
      return "good";
    case "procedural":
      return "warn";
    case "working":
      return "neutral";
    case "project":
      return "info";
    case "strategic":
      return "warn";
    default:
      return "neutral";
  }
}

function verificationTone(verification: Memory["verification"]): BadgeTone {
  switch (verification) {
    case "verified":
    case "user_provided":
      return "good";
    case "ai_generated":
    case "inference":
      return "info";
    case "conflicting":
    case "outdated":
      return "bad";
    default:
      return "neutral";
  }
}

// Group by the UTC calendar day of the timestamp: stable across time zones.
function dayKey(iso: string): string {
  const time = Date.parse(iso);
  if (Number.isNaN(time)) return "unknown";
  return new Date(time).toISOString().slice(0, 10);
}

function formatDay(key: string): string {
  if (key === "unknown") return "Unknown date";
  const date = new Date(`${key}T00:00:00Z`);
  return date.toLocaleDateString(undefined, {
    weekday: "short",
    year: "numeric",
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  });
}

function formatTime(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
}

export default function Timeline() {
  const [memories, setMemories] = useState<Memory[]>([]);
  const [limit, setLimit] = useState(20);
  const [offset, setOffset] = useState(0);
  const [includeArchived, setIncludeArchived] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .timeline({ limit, offset, includeArchived })
      .then((list) => {
        if (cancelled) return;
        // Newest first regardless of backend ordering.
        setMemories(
          [...list].sort((a, b) => b.created_at.localeCompare(a.created_at)),
        );
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [limit, offset, includeArchived]);

  const groups = useMemo(() => {
    const map = new Map<string, Memory[]>();
    memories.forEach((memory) => {
      const key = dayKey(memory.created_at);
      const bucket = map.get(key);
      if (bucket) bucket.push(memory);
      else map.set(key, [memory]);
    });
    return Array.from(map.entries());
  }, [memories]);

  return (
    <>
      <PageHeader
        title="Timeline"
        subtitle="Memory history in chronological order."
        actions={<Badge tone="info">page {Math.floor(offset / limit) + 1}</Badge>}
      />

      <Card>
        <div className="filter-row">
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={includeArchived}
              onChange={(event) => {
                setIncludeArchived(event.target.checked);
                setOffset(0);
              }}
            />
            Include archived
          </label>
          <Field label="Page size">
            <select
              value={limit}
              onChange={(event) => {
                setLimit(Number(event.target.value));
                setOffset(0);
              }}
            >
              {PAGE_SIZES.map((size) => (
                <option key={size} value={size}>
                  {size}
                </option>
              ))}
            </select>
          </Field>
          <div className="pill-row push-right">
            <Button
              variant="ghost"
              disabled={offset === 0 || loading}
              onClick={() => setOffset(Math.max(0, offset - limit))}
            >
              Previous
            </Button>
            <Button
              variant="ghost"
              disabled={loading || memories.length < limit}
              onClick={() => setOffset(offset + limit)}
            >
              Next
            </Button>
          </div>
        </div>
      </Card>

      <Card
        title="History"
        actions={<Badge tone="info">{memories.length} shown</Badge>}
      >
        {loading ? <Loading label="Loading timeline…" /> : null}
        {error ? <ErrorBanner message={error} /> : null}
        {!loading && !error && memories.length === 0 ? (
          <EmptyState
            title="No memories"
            description={
              includeArchived
                ? "Nothing in this vault yet."
                : "No active memories. Try including archived."
            }
          />
        ) : null}
        {!loading && !error ? (
          <div className="list">
            {groups.map(([key, items]) => (
              <section
                className="timeline-group"
                key={key}
                data-testid="timeline-group"
              >
                <h3 className="timeline-date">{formatDay(key)}</h3>
                {items.map((memory) => (
                  <article
                    key={memory.id}
                    className="timeline-entry"
                    data-testid="timeline-entry"
                  >
                    <div className="timeline-meta">
                      <Badge tone={kindTone(memory.kind)}>{memory.kind}</Badge>
                      <Badge tone={verificationTone(memory.verification)}>
                        {memory.verification}
                      </Badge>
                      <span>{formatTime(memory.created_at)}</span>
                      <span>· importance {memory.importance.toFixed(2)}</span>
                      {memory.archived_at ? (
                        <Badge tone="warn">archived</Badge>
                      ) : null}
                    </div>
                    <div className="snippet">{memory.content}</div>
                    {memory.tags.length ? (
                      <div className="pill-row">
                        {memory.tags.map((tag) => (
                          <Badge key={tag} tone="neutral">
                            #{tag}
                          </Badge>
                        ))}
                      </div>
                    ) : null}
                  </article>
                ))}
              </section>
            ))}
          </div>
        ) : null}
      </Card>
    </>
  );
}

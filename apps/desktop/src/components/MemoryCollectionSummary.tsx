import { useEffect, useState } from "react";
import { api } from "../api";
import { useI18n, type MessageKey } from "../i18n";
import type { AttributedStatement, CollectionSummary } from "../types";
import { Dialog } from "./Dialog";
import { Notice } from "./Notice";
import { Badge, Button, ErrorBanner } from "./ui";

/**
 * Summarize the memories currently listed, not the whole vault.
 *
 * The backend batches by context budget and reports which ids were included,
 * omitted or truncated; the summary can be saved as a new memory only by an
 * explicit click.
 */
export function MemoryCollectionSummary({
  memoryIds,
  onCreated,
}: {
  memoryIds: string[];
  onCreated?: () => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [summary, setSummary] = useState<CollectionSummary | null>(null);
  const [saved, setSaved] = useState(false);
  const [attribution, setAttribution] =
    useState<AttributedStatement[] | null>(null);

  // Attribution is advisory and optional: a failure never hides the summary.
  useEffect(() => {
    if (!summary) {
      setAttribution(null);
      return;
    }
    let live = true;
    api
      .attributeSummary(summary.summary, summary.includedIds)
      .then((rows) => {
        if (live) setAttribution(rows);
      })
      .catch(() => {
        if (live) setAttribution(null);
      });
    return () => {
      live = false;
    };
  }, [summary]);

  async function start(): Promise<void> {
    setOpen(true);
    setLoading(true);
    setError(null);
    setSummary(null);
    setSaved(false);
    try {
      const status = await api.memoryAiStatus();
      if (!status.available) {
        setError(status.reason ?? t("memories.ai.noProvider"));
        return;
      }
      setSummary(await api.memoryAiSummarize(memoryIds));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }

  async function cancel(): Promise<void> {
    try {
      await api.memoryAiCancel();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function save(): Promise<void> {
    if (!summary) return;
    try {
      await api.createMemory({
        kind: "semantic",
        content: summary.summary,
        abstraction: null,
        tags: ["ai-summary"],
        cueAnchors: [],
        confidence: 0.6,
        verification: "ai_generated",
        importance: 0.5,
        metadata: {
          origin: "ai_summary",
          model: summary.model,
          source_ids: summary.includedIds,
        },
      });
      setSaved(true);
      onCreated?.();
    } catch (cause) {
      setError(String(cause));
    }
  }

  return (
    <>
      <Button variant="ghost" onClick={() => void start()} disabled={memoryIds.length === 0}>
        {t("memories.ai.summarizePage")} ({memoryIds.length})
      </Button>
      <Dialog
        open={open}
        title={t("memories.ai.summarizePageTitle", { count: memoryIds.length })}
        onClose={() => setOpen(false)}
        busy={loading}
        footer={
          loading ? (
            <Button variant="ghost" onClick={() => void cancel()}>
              {t("memories.ai.cancel")}
            </Button>
          ) : (
            <>
              <Button variant="ghost" onClick={() => setOpen(false)}>
                {t("memories.ai.reject")}
              </Button>
              {summary && !saved ? (
                <Button onClick={() => void save()}>{t("memories.ai.saveSummary")}</Button>
              ) : null}
            </>
          )
        }
      >
        <div className="detail-stack">
          <Notice>{t("memories.ai.reviewNotice")}</Notice>
          {loading ? <p className="muted">{t("memories.ai.running")}</p> : null}
          {error ? <ErrorBanner message={error} /> : null}
          {summary ? (
            <div className="detail-section">
              <p>{summary.summary}</p>
              <p className="muted small">
                {t("memories.ai.coverage", {
                  included: summary.includedIds.length,
                  omitted: summary.omittedIds.length,
                  truncated: summary.truncatedIds.length,
                })}
              </p>
              {summary.includedIds.length > 0 ? (
                <p className="muted small">
                  {t("memories.ai.sources")}:{" "}
                  {summary.includedIds.map((id) => id.slice(0, 8)).join(", ")}
                </p>
              ) : null}
              {attribution ? (
                <ul className="list">
                  {attribution.map((row, index) => (
                    <li key={index} className="muted small">
                      <Badge
                        tone={
                          row.support === "direct"
                            ? "good"
                            : row.support === "partial"
                              ? "warn"
                              : "bad"
                        }
                      >
                        {t(
                          `memories.ai.support.${row.support}` as MessageKey,
                        )}
                      </Badge>{" "}
                      {row.text}
                      {row.sourceIds.length > 0
                        ? ` (${row.sourceIds
                            .map((id) => id.slice(0, 8))
                            .join(", ")})`
                        : ""}
                      {row.explanation ? (
                        <p className="muted small">{row.explanation}</p>
                      ) : null}
                      {row.sourceExcerpts?.map((excerpt) => (
                        <p key={excerpt.sourceId} className="muted small">
                          “{excerpt.excerpt}” ({excerpt.sourceId.slice(0, 8)})
                        </p>
                      ))}
                    </li>
                  ))}
                </ul>
              ) : null}
            </div>
          ) : null}
        </div>
      </Dialog>
    </>
  );
}

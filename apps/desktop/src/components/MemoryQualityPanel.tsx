import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import { useI18n, type MessageKey } from "../i18n";
import type {
  CollectionSummary,
  MemoryAiStatus,
  MemoryDetail,
  MemoryPairAssessment,
  QualityDecisionStatus,
  QualityIssue,
  QualityIssueKind,
  QualityScanReport,
  RelatedKnowledge,
} from "../types";
import { Badge, Button, Card, EmptyState, ErrorBanner, Loading } from "./ui";
import { RelatedKnowledgeList } from "./RelatedKnowledgeList";
import { ConfirmDialog } from "./ConfirmDialog";

const KINDS: QualityIssueKind[] = [
  "duplicate",
  "near_duplicate",
  "contradiction",
  "outdated",
  "uncertain",
  "weak_provenance",
];

type StatusFilter = "all" | "open" | QualityDecisionStatus;
type SortOrder = "default" | "confidence" | "kind";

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

function relationTone(
  relation: MemoryPairAssessment["relation"],
): "good" | "warn" | "bad" | "neutral" {
  switch (relation) {
    case "conflict":
      return "bad";
    case "same_fact":
      return "warn";
    case "additional_information":
      return "good";
    default:
      return "neutral";
  }
}

/**
 * Side-by-side records for one issue. Loaded on demand so a scan stays cheap,
 * and read-only: it never edits either memory.
 */
function MemoryComparison({ ids }: { ids: string[] }) {
  const { t } = useI18n();
  const [details, setDetails] = useState<MemoryDetail[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const key = ids.join(",");

  useEffect(() => {
    let active = true;
    setDetails(null);
    setError(null);
    Promise.all(ids.map((id) => api.getMemory(id)))
      .then((rows) => {
        if (active) setDetails(rows);
      })
      .catch((cause) => {
        if (active) setError(String(cause));
      });
    return () => {
      active = false;
    };
    // `key` captures the ids; the array identity changes every render.
  }, [key]);

  if (error) {
    return (
      <p className="muted small">
        {t("quality.compareFailed")} {error}
      </p>
    );
  }
  if (!details) {
    return <p className="muted small">{t("quality.compareLoading")}</p>;
  }
  return (
    <div className="memory-compare">
      {details.map((detail) => (
        <article key={detail.memory.id} aria-label={detail.memory.id}>
          <div className="row-actions">
            <Badge tone="neutral">{detail.memory.kind}</Badge>
            <code>{detail.memory.id.slice(0, 8)}</code>
          </div>
          <p className="memory-content">{detail.memory.content}</p>
          <p className="muted small">
            {t("quality.verification", { value: detail.memory.verification })}
          </p>
          <p className="muted small">
            {t("quality.revision", { revision: String(detail.memory.revision) })}
          </p>
          <p className="muted small">
            {t("quality.created", { value: detail.memory.created_at.slice(0, 10) })} ·{" "}
            {t("quality.updated", { value: detail.memory.updated_at.slice(0, 10) })}
          </p>
          <p className="muted small">
            {t("quality.source")}:{" "}
            {detail.sources.length > 0
              ? detail.sources
                  .map((source) => source.document_id ?? String(source.id))
                  .join(", ")
              : t("quality.noSource")}
          </p>
        </article>
      ))}
    </div>
  );
}

/**
 * Review duplicate, conflict, outdated and provenance issues.
 *
 * Decisions are stored next to the issue id and never modify memories. Editing
 * and merging stay in the ordinary memory views, which preserve revisions.
 * AI comparison is one explicit pair at a time and is advisory only.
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
  const [kindFilter, setKindFilter] = useState<"all" | QualityIssueKind>("all");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [sortOrder, setSortOrder] = useState<SortOrder>("default");
  const [relatedTo, setRelatedTo] = useState<string | null>(null);
  const [compareIssue, setCompareIssue] = useState<string | null>(null);
  const [aiBusyIssue, setAiBusyIssue] = useState<string | null>(null);
  const [aiError, setAiError] = useState<string | null>(null);
  const [aiErrorIssue, setAiErrorIssue] = useState<string | null>(null);
  const [aiNotice, setAiNotice] = useState<string | null>(null);
  const [copiedIssue, setCopiedIssue] = useState<string | null>(null);
  const [aiStatus, setAiStatus] = useState<MemoryAiStatus | null>(null);
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [assessments, setAssessments] = useState<
    Record<string, MemoryPairAssessment>
  >({});
  // Related-knowledge inspection for the memory selected with "Related issues".
  const [related, setRelated] = useState<RelatedKnowledge[] | null>(null);
  const [relatedMeta, setRelatedMeta] = useState<{
    scanned: number;
    bounded: boolean;
  } | null>(null);
  const [relatedLoading, setRelatedLoading] = useState(false);
  const [relatedError, setRelatedError] = useState<string | null>(null);
  const [relatedSummary, setRelatedSummary] =
    useState<CollectionSummary | null>(null);
  const [summaryBusy, setSummaryBusy] = useState(false);
  // Inline supersession form for one two-memory issue.
  const [supersedeIssue, setSupersedeIssue] = useState<string | null>(null);
  const [supersededChoice, setSupersededChoice] = useState("");
  // Confirmation before removing a recorded supersession link.
  const [undoIssue, setUndoIssue] = useState<QualityIssue | null>(null);
  const [undoBusy, setUndoBusy] = useState(false);
  const scanId = useRef(0);

  useEffect(() => {
    let live = true;
    api
      .memoryAiStatus()
      .then((status) => {
        if (live) setAiStatus(status);
      })
      .catch(() => {
        // The comparison command reports its own error; the scan still works.
      });
    return () => {
      live = false;
    };
  }, []);

  // Related knowledge is fetched only when a memory is selected, and a late
  // reply for an older selection is dropped.
  useEffect(() => {
    setRelatedSummary(null);
    setRelatedError(null);
    setRelatedMeta(null);
    if (!relatedTo) {
      setRelated(null);
      setRelatedLoading(false);
      return;
    }
    let live = true;
    setRelated(null);
    setRelatedLoading(true);
    api
      .qualityRelatedMemories(relatedTo, 20)
      .then((next) => {
        if (live) {
          setRelated(next.rows);
          setRelatedMeta({ scanned: next.scanned, bounded: next.bounded });
        }
      })
      .catch((cause) => {
        if (live) setRelatedError(String(cause));
      })
      .finally(() => {
        if (live) setRelatedLoading(false);
      });
    return () => {
      live = false;
    };
  }, [relatedTo]);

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

  const visible = useMemo(() => {
    const list = (report?.issues ?? []).filter((issue) => {
      if (kindFilter !== "all" && issue.kind !== kindFilter) return false;
      if (statusFilter === "open" && issue.decision) return false;
      if (statusFilter !== "all" && statusFilter !== "open") {
        if (issue.decision?.status !== statusFilter) return false;
      }
      if (relatedTo && !issue.memoryIds.includes(relatedTo)) return false;
      return true;
    });
    if (sortOrder === "confidence") {
      list.sort(
        (a, b) => b.confidence - a.confidence || a.id.localeCompare(b.id),
      );
    } else if (sortOrder === "kind") {
      list.sort(
        (a, b) => a.kind.localeCompare(b.kind) || a.id.localeCompare(b.id),
      );
    }
    return list;
  }, [report, kindFilter, statusFilter, sortOrder, relatedTo]);

  async function decide(
    issue: QualityIssue,
    status: QualityDecisionStatus,
  ): Promise<void> {
    setBusyIssue(issue.id);
    setError(null);
    try {
      const note = notes[issue.id]?.trim();
      await api.qualityDecide(issue.id, status, note || undefined);
      setNotes((current) => ({ ...current, [issue.id]: "" }));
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

  async function compareWithAi(issue: QualityIssue): Promise<void> {
    setAiBusyIssue(issue.id);
    setAiError(null);
    setAiErrorIssue(null);
    setAiNotice(null);
    setCopiedIssue(null);
    try {
      const assessment = await api.qualityAiCompare(issue.id);
      setAssessments((current) => ({ ...current, [issue.id]: assessment }));
    } catch (cause) {
      const message = String(cause);
      if (/cancel|stopped|abort/i.test(message)) {
        setAiNotice(t("quality.compareAiStopped"));
      } else {
        setAiError(message);
        setAiErrorIssue(issue.id);
      }
    } finally {
      setAiBusyIssue(null);
    }
  }

  /** Plain-text advisory report for one comparison, for copying elsewhere. */
  function assessmentReport(
    issue: QualityIssue,
    assessment: MemoryPairAssessment,
  ): string {
    const relation = t(`quality.relation.${assessment.relation}` as MessageKey);
    const lines = [
      `${t("quality.aiAssisted")}: ${t(`quality.kind.${issue.kind}` as MessageKey)}`,
      t("quality.compareAiModel", { model: assessment.model }),
      relation,
      t("quality.confidence", { value: assessment.confidence.toFixed(2) }),
      "",
      `${t("quality.evidence")}:`,
      ...assessment.evidence.map((line) => `- ${line}`),
    ];
    if (assessment.quotes.length > 0) {
      lines.push("", `${t("quality.verifiedQuotes")}:`);
      for (const quote of assessment.quotes) {
        lines.push(
          `- ${t("quality.aiQuoteFrom", { id: quote.memoryId.slice(0, 8) })}: “${quote.text}”`,
        );
      }
    }
    return lines.join("\n");
  }

  async function copyAssessment(
    issue: QualityIssue,
    assessment: MemoryPairAssessment,
  ): Promise<void> {
    try {
      await navigator.clipboard.writeText(assessmentReport(issue, assessment));
      setCopiedIssue(issue.id);
    } catch (cause) {
      setAiError(String(cause));
      setAiErrorIssue(issue.id);
    }
  }

  function useAssessmentAsNote(
    issue: QualityIssue,
    assessment: MemoryPairAssessment,
  ): void {
    const relation = t(`quality.relation.${assessment.relation}` as MessageKey);
    setNotes((current) => ({
      ...current,
      [issue.id]: `${t("quality.aiAssisted")}: ${relation} (${assessment.confidence.toFixed(2)}, ${assessment.model})`,
    }));
  }

  function changeStatus(next: StatusFilter): void {
    setStatusFilter(next);
    if ((next === "dismissed" || next === "resolved") && !includeDecided) {
      setIncludeDecided(true);
      void load(true);
    }
  }

  /** Summarize the inspected memory and its strongest related records. */
  async function summarizeRelated(): Promise<void> {
    if (!relatedTo) return;
    const ids = [relatedTo];
    for (const row of (related ?? []).slice(0, 8)) {
      if (!ids.includes(row.memoryId)) ids.push(row.memoryId);
    }
    setSummaryBusy(true);
    setRelatedError(null);
    try {
      setRelatedSummary(await api.memoryAiSummarize(ids));
    } catch (cause) {
      setRelatedError(String(cause));
    } finally {
      setSummaryBusy(false);
    }
  }

  /** Link the chosen memory as superseded by the other one and resolve. */
  async function supersede(issue: QualityIssue): Promise<void> {
    if (issue.memoryIds.length !== 2) return;
    const superseded = issue.memoryIds.includes(supersededChoice)
      ? supersededChoice
      : issue.memoryIds[0];
    const by = issue.memoryIds.find((id) => id !== superseded);
    if (!by) return;
    setBusyIssue(issue.id);
    setError(null);
    try {
      const note = notes[issue.id]?.trim();
      await api.qualitySupersede(issue.id, by, superseded, note || undefined);
      setNotes((current) => ({ ...current, [issue.id]: "" }));
      setSupersedeIssue(null);
      await load(includeDecided);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusyIssue(null);
    }
  }

  /** Remove the stored supersedes link and reopen the issue. */
  async function undoSupersession(): Promise<void> {
    if (!undoIssue) return;
    setUndoBusy(true);
    setError(null);
    try {
      await api.qualityUnsupersede(undoIssue.id);
      setUndoIssue(null);
      await load(includeDecided);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setUndoBusy(false);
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
          <Badge tone={report.openTotal === 0 ? "good" : "warn"}>
            {t("quality.openTotal", { count: report.openTotal })}
          </Badge>
        ) : null}
        {report ? (
          <span className="muted small">
            {t("quality.shownOf", {
              shown: visible.length,
              total: report.issues.length,
            })}
          </span>
        ) : null}
        {aiStatus?.available ? (
          <span className="muted small">
            {t("quality.compareAiModel", { model: aiStatus.model })}
          </span>
        ) : null}
      </div>

      {report ? (
        <div className="row-actions">
          <label className="muted small">
            {t("quality.filterKind")}{" "}
            <select
              value={kindFilter}
              onChange={(event) =>
                setKindFilter(event.target.value as "all" | QualityIssueKind)
              }
            >
              <option value="all">{t("quality.filterAll")}</option>
              {KINDS.map((kind) => (
                <option key={kind} value={kind}>
                  {t(`quality.kind.${kind}` as MessageKey)}
                </option>
              ))}
            </select>
          </label>
          <label className="muted small">
            {t("quality.filterStatus")}{" "}
            <select
              value={statusFilter}
              onChange={(event) =>
                changeStatus(event.target.value as StatusFilter)
              }
            >
              <option value="all">{t("quality.filterAll")}</option>
              <option value="open">{t("quality.statusOpen")}</option>
              <option value="dismissed">{t("quality.statusDismissed")}</option>
              <option value="resolved">{t("quality.statusResolved")}</option>
            </select>
          </label>
          <label className="muted small">
            {t("quality.sort")}{" "}
            <select
              value={sortOrder}
              onChange={(event) =>
                setSortOrder(event.target.value as SortOrder)
              }
            >
              <option value="default">{t("quality.sortDefault")}</option>
              <option value="confidence">{t("quality.sortConfidence")}</option>
              <option value="kind">{t("quality.sortKind")}</option>
            </select>
          </label>
          {relatedTo ? (
            <span className="row-actions">
              <Badge tone="neutral">
                {t("quality.relatedTo", { id: relatedTo.slice(0, 8) })}
              </Badge>
              <Button variant="ghost" onClick={() => setRelatedTo(null)}>
                {t("quality.clearRelated")}
              </Button>
            </span>
          ) : null}
        </div>
      ) : null}

      {relatedTo ? (
        <div className="stack-tight">
          <div className="row-actions">
            <strong>{t("quality.relatedKnowledge")}</strong>
            <code>{relatedTo.slice(0, 8)}</code>
            {relatedLoading ? (
              <span className="muted small">{t("quality.relatedLoading")}</span>
            ) : null}
            <Button
              variant="ghost"
              disabled={summaryBusy || aiStatus?.available === false}
              onClick={() => void summarizeRelated()}
            >
              {summaryBusy
                ? t("quality.summarizing")
                : t("quality.summarizeRelated")}
            </Button>
          </div>
          {relatedError ? <ErrorBanner message={relatedError} /> : null}
          {related ? (
            <RelatedKnowledgeList
              rows={related}
              onOpenMemory={onOpenMemory}
              onExplore={(id) => setRelatedTo(id)}
            />
          ) : null}
          {relatedMeta?.bounded ? (
            <p className="muted small">
              {t("quality.relatedBounded", {
                scanned: String(relatedMeta.scanned),
              })}
            </p>
          ) : null}
          {relatedSummary ? (
            <div className="stack-tight">
              <p>{relatedSummary.summary}</p>
              <p className="muted small">
                {t("quality.summarySources", {
                  included: String(relatedSummary.includedIds.length),
                  omitted: String(relatedSummary.omittedIds.length),
                  truncated: String(relatedSummary.truncatedIds.length),
                })}
              </p>
              <p className="muted small">
                {relatedSummary.includedIds
                  .map((id) => id.slice(0, 8))
                  .join(", ")}
              </p>
            </div>
          ) : null}
        </div>
      ) : null}

      {error ? (
        <>
          <ErrorBanner message={error} />
          <p className="muted small">{t("quality.recovery")}</p>
        </>
      ) : null}
      {aiError ? (
        <>
          <ErrorBanner message={aiError} />
          <p className="muted small">{t("quality.compareAiHint")}</p>
        </>
      ) : null}
      {aiNotice ? <p className="muted small">{aiNotice}</p> : null}
      {loading && !report ? <Loading label={t("quality.scanning")} /> : null}
      {report && report.issues.length === 0 ? (
        <EmptyState title={t("quality.empty")} />
      ) : null}
      {report && report.issues.length > 0 && visible.length === 0 ? (
        <EmptyState title={t("quality.empty")} />
      ) : null}
      {visible.length > 0 ? (
        <ul className="list">
          {visible.map((issue) => {
            const assessment = assessments[issue.id];
            const canCompareAi = issue.memoryIds.length === 2;
            return (
              <li key={issue.id}>
                <div className="row-actions">
                  <Badge tone={kindTone(issue.kind)}>
                    {t(`quality.kind.${issue.kind}` as MessageKey)}
                  </Badge>
                  <Badge tone="neutral">
                    {t(
                      `quality.assessment.${issue.assessment}` as MessageKey,
                    )}
                  </Badge>
                  <Badge
                    tone={issue.certainty === "definite" ? "warn" : "neutral"}
                  >
                    {issue.certainty === "definite"
                      ? t("quality.definite")
                      : t("quality.candidate")}
                  </Badge>
                  <span className="muted small">
                    {t("quality.confidence", {
                      value: issue.confidence.toFixed(2),
                    })}
                  </span>
                  <span className="muted small">
                    {t("quality.deterministicCheck")}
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
                    <Button
                      variant="ghost"
                      onClick={() => setRelatedTo(issue.memoryIds[0] ?? null)}
                    >
                      {t("quality.relatedIssues")}
                    </Button>
                  </div>
                ) : null}
                {issue.memoryIds.length > 0 ? (
                  <div className="row-actions">
                    <Button
                      variant="ghost"
                      onClick={() =>
                        setCompareIssue((current) =>
                          current === issue.id ? null : issue.id,
                        )
                      }
                    >
                      {t("quality.compareMemories")}
                    </Button>
                    {canCompareAi ? (
                      <>
                        <Button
                          variant="ghost"
                          disabled={
                            aiBusyIssue !== null || aiStatus?.available === false
                          }
                          onClick={() => void compareWithAi(issue)}
                        >
                          {aiBusyIssue === issue.id
                            ? t("quality.compareAiRunning")
                            : aiErrorIssue === issue.id
                              ? t("quality.compareAiRetry")
                              : t("quality.compareAi")}
                        </Button>
                        {aiBusyIssue === issue.id ? (
                          <Button
                            variant="ghost"
                            onClick={() => void api.memoryAiCancel()}
                          >
                            {t("quality.compareAiStop")}
                          </Button>
                        ) : null}
                      </>
                    ) : null}
                  </div>
                ) : null}
                {compareIssue === issue.id ? (
                  <MemoryComparison ids={issue.memoryIds} />
                ) : null}
                {canCompareAi ? (
                  <p className="muted small">
                    {aiStatus?.available === false
                      ? `${t("quality.compareAiUnavailable")} ${
                          aiStatus.reason ?? ""
                        }`
                      : t("quality.compareAiHint")}
                  </p>
                ) : null}
                {assessment ? (
                  <div>
                    <div className="row-actions">
                      <Badge tone={relationTone(assessment.relation)}>
                        {t(
                          `quality.relation.${assessment.relation}` as MessageKey,
                        )}
                      </Badge>
                      <Badge tone="neutral">{t("quality.aiAssisted")}</Badge>
                      <span className="muted small">
                        {t("quality.confidence", {
                          value: assessment.confidence.toFixed(2),
                        })}
                      </span>
                      <span className="muted small">
                        {t("quality.compareAiModel", {
                          model: assessment.model,
                        })}
                      </span>
                      {assessment.repaired ? (
                        <Badge tone="warn">{t("quality.aiRepaired")}</Badge>
                      ) : null}
                    </div>
                    <ul className="list">
                      {assessment.evidence.map((line, index) => (
                        <li
                          key={`${issue.id}-ai-${index}`}
                          className="muted small"
                        >
                          {line}
                        </li>
                      ))}
                    </ul>
                    {assessment.quotes.length > 0 ? (
                      <ul className="list">
                        {assessment.quotes.map((quote, index) => (
                          <li
                            key={`${issue.id}-quote-${index}`}
                            className="muted small"
                          >
                            {t("quality.aiQuoteFrom", {
                              id: quote.memoryId.slice(0, 8),
                            })}
                            : “{quote.text}”
                          </li>
                        ))}
                      </ul>
                    ) : null}
                    <div className="row-actions">
                      <Button
                        variant="ghost"
                        onClick={() => useAssessmentAsNote(issue, assessment)}
                      >
                        {t("quality.useAiAsNote")}
                      </Button>
                      <Button
                        variant="ghost"
                        onClick={() => void copyAssessment(issue, assessment)}
                      >
                        {copiedIssue === issue.id
                          ? t("quality.copyAiReportDone")
                          : t("quality.copyAiReport")}
                      </Button>
                      <Button
                        variant="ghost"
                        onClick={() =>
                          setAssessments((current) => {
                            const next = { ...current };
                            delete next[issue.id];
                            return next;
                          })
                        }
                      >
                        {t("quality.discardAi")}
                      </Button>
                    </div>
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
                        tone={
                          issue.decision.status === "resolved"
                            ? "good"
                            : "neutral"
                        }
                      >
                        {issue.decision.status === "resolved"
                          ? t("quality.resolved")
                          : t("quality.dismissed")}
                      </Badge>
                      {issue.decision.note ? (
                        <span className="muted small">
                          {issue.decision.note}
                        </span>
                      ) : null}
                      <Button
                        variant="ghost"
                        disabled={busyIssue === issue.id}
                        onClick={() => void reopen(issue)}
                      >
                        {t("quality.reopen")}
                      </Button>
                      {issue.decision.note?.startsWith("Superseded by ") ? (
                        <Button
                          variant="ghost"
                          disabled={busyIssue === issue.id}
                          onClick={() => setUndoIssue(issue)}
                        >
                          {t("quality.undoSupersede")}
                        </Button>
                      ) : null}
                    </>
                  ) : (
                    <>
                      <input
                        type="text"
                        className="note-input"
                        value={notes[issue.id] ?? ""}
                        placeholder={t("quality.notePlaceholder")}
                        aria-label={t("quality.note")}
                        onChange={(event) =>
                          setNotes((current) => ({
                            ...current,
                            [issue.id]: event.target.value,
                          }))
                        }
                      />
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
                      {issue.memoryIds.length === 2 ? (
                        <Button
                          variant="ghost"
                          disabled={busyIssue === issue.id}
                          onClick={() => {
                            setSupersedeIssue(issue.id);
                            setSupersededChoice(issue.memoryIds[0]);
                          }}
                        >
                          {t("quality.supersede")}
                        </Button>
                      ) : null}
                    </>
                  )}
                </div>
                {supersedeIssue === issue.id && issue.memoryIds.length === 2 ? (
                  <div className="row-actions">
                    <label className="muted small">
                      {t("quality.supersedeWhich")}{" "}
                      <select
                        value={supersededChoice}
                        onChange={(event) =>
                          setSupersededChoice(event.target.value)
                        }
                      >
                        {issue.memoryIds.map((id) => (
                          <option key={id} value={id}>
                            {id.slice(0, 8)}
                          </option>
                        ))}
                      </select>
                    </label>
                    <span className="muted small">
                      {t("quality.supersedeHint", {
                        by: (issue.memoryIds.find(
                          (id) => id !== supersededChoice,
                        ) ?? "").slice(0, 8),
                      })}
                    </span>
                    <Button
                      disabled={busyIssue === issue.id}
                      onClick={() => void supersede(issue)}
                    >
                      {t("quality.supersedeConfirm")}
                    </Button>
                    <Button
                      variant="ghost"
                      onClick={() => setSupersedeIssue(null)}
                    >
                      {t("quality.supersedeCancel")}
                    </Button>
                  </div>
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}
      {report?.bounded ? <p className="muted small">{t("quality.bounded")}</p> : null}
      <ConfirmDialog
        open={undoIssue !== null}
        title={t("quality.undoSupersedeTitle")}
        description={t("quality.undoSupersedeDescription")}
        confirmLabel={t("quality.undoSupersede")}
        busy={undoBusy}
        onCancel={() => setUndoIssue(null)}
        onConfirm={() => void undoSupersession()}
      />
    </Card>
  );
}

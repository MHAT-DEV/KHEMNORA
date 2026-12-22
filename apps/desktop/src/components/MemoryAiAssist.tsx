import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type {
  AiFact,
  CollectionSummary,
  Memory,
  MemoryAiStatus,
  MemoryEnrichment,
  StructuredExtraction,
} from "../types";
import { Dialog } from "./Dialog";
import { Notice } from "./Notice";
import { Badge, Button, ErrorBanner } from "./ui";

type Mode = "enrich" | "summarize" | "extract";

/**
 * Local-model assist for one memory: improve, summarize or extract knowledge.
 *
 * Every result is a proposal. Nothing is saved until the user applies it, and
 * apply goes through the ordinary update/create APIs so revisions and audit
 * entries are preserved.
 */
export function MemoryAiAssist({
  memory,
  onApplied,
  onCreated,
}: {
  memory: Memory;
  onApplied?: (memory: Memory) => void;
  onCreated?: () => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState<MemoryAiStatus | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const cancelRequested = useRef(false);
  // Every run gets an id; a late reply from an older run is discarded.
  const requestId = useRef(0);
  const [enrichment, setEnrichment] = useState<MemoryEnrichment | null>(null);
  const [editedContent, setEditedContent] = useState("");
  const [includeTags, setIncludeTags] = useState(true);
  const [summary, setSummary] = useState<CollectionSummary | null>(null);
  const [summarySaved, setSummarySaved] = useState(false);
  const [extraction, setExtraction] = useState<StructuredExtraction | null>(null);
  const [selectedSuggestions, setSelectedSuggestions] = useState<Set<number>>(new Set());
  const [created, setCreated] = useState(0);

  function reset(): void {
    setError(null);
    setNotice(null);
    cancelRequested.current = false;
    setEnrichment(null);
    setSummary(null);
    setSummarySaved(false);
    setExtraction(null);
    setSelectedSuggestions(new Set());
    setCreated(0);
  }

  // Switching memory invalidates any in-flight proposal for the old one.
  useEffect(() => {
    requestId.current++;
    setOpen(false);
    setLoading(false);
    reset();
    // Only memory identity matters; reset is recreated every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [memory.id]);

  async function start(next: Mode): Promise<void> {
    const id = ++requestId.current;
    setOpen(true);
    reset();
    setLoading(true);
    try {
      const current = await api.memoryAiStatus();
      if (requestId.current !== id) return;
      setStatus(current);
      if (!current.available) {
        setError(current.reason ?? t("memories.ai.noProvider"));
        return;
      }
      if (next === "enrich") {
        const result = await api.memoryAiEnrich(memory.id);
        if (requestId.current !== id) return;
        setEnrichment(result);
        setEditedContent(result.improvedContent ?? memory.content);
      } else if (next === "summarize") {
        const result = await api.memoryAiSummarize([memory.id]);
        if (requestId.current !== id) return;
        setSummary(result);
      } else {
        const result = await api.memoryAiExtract(memory.content);
        if (requestId.current !== id) return;
        setExtraction(result);
        setSelectedSuggestions(new Set(result.suggestedMemories.map((_, index) => index)));
      }
    } catch (cause) {
      if (requestId.current === id) {
        setError(cancelRequested.current ? t("memories.ai.cancelled") : String(cause));
      }
    } finally {
      if (requestId.current === id) setLoading(false);
    }
  }

  async function cancel(): Promise<void> {
    // Invalidate the running request before asking the backend to stop, so a
    // reply that arrives anyway cannot repopulate the panel.
    requestId.current++;
    cancelRequested.current = true;
    setLoading(false);
    try {
      await api.memoryAiCancel();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function applyEnrichment(): Promise<void> {
    if (!enrichment) return;
    setError(null);
    try {
      const tags = includeTags
        ? Array.from(new Set([...memory.tags, ...enrichment.suggestedTags]))
        : null;
      const updated = await api.updateMemory(memory.id, {
        content: editedContent !== memory.content ? editedContent : null,
        abstraction: enrichment.summary,
        tags,
        archive: false,
        restore: false,
        note: "AI enrichment (reviewed)",
        expectedRevision: memory.revision,
      });
      setNotice(t("memories.ai.applied"));
      onApplied?.(updated);
      setOpen(false);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function saveSummary(): Promise<void> {
    if (!summary) return;
    setError(null);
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
      setSummarySaved(true);
      setNotice(t("memories.ai.summarySaved"));
      onCreated?.();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function createSelected(): Promise<void> {
    if (!extraction) return;
    setError(null);
    let count = 0;
    try {
      for (const [index, suggestion] of extraction.suggestedMemories.entries()) {
        if (!selectedSuggestions.has(index)) continue;
        await api.createMemory({
          kind: suggestion.kind,
          content: suggestion.content,
          abstraction: null,
          tags: suggestion.tags,
          cueAnchors: suggestion.cue_anchors,
          confidence: suggestion.confidence,
          verification: "ai_generated",
          importance: 0.5,
          metadata: { origin: "ai_extraction", model: extraction.model },
        });
        count += 1;
      }
      setCreated(count);
      setNotice(t("memories.ai.created", { count }));
      onCreated?.();
    } catch (cause) {
      setError(String(cause));
    }
  }

  function toggleSuggestion(index: number): void {
    const next = new Set(selectedSuggestions);
    if (next.has(index)) next.delete(index);
    else next.add(index);
    setSelectedSuggestions(next);
  }

  const title = `${t("memories.ai.title")} · ${memory.id.slice(0, 12)}`;
  const canApplyEnrichment =
    enrichment !== null &&
    (editedContent !== memory.content ||
      enrichment.summary !== null ||
      (includeTags && enrichment.suggestedTags.length > 0));
  const footer = loading ? (
    <>
      <Button variant="ghost" onClick={() => void cancel()}>
        {t("memories.ai.cancel")}
      </Button>
    </>
  ) : (
    <>
      <Button variant="ghost" onClick={() => setOpen(false)}>
        {t("memories.ai.reject")}
      </Button>
      {enrichment && canApplyEnrichment ? (
        <Button onClick={() => void applyEnrichment()}>{t("memories.ai.apply")}</Button>
      ) : null}
      {summary && !summarySaved ? (
        <Button onClick={() => void saveSummary()}>{t("memories.ai.saveSummary")}</Button>
      ) : null}
      {extraction && selectedSuggestions.size > 0 && created === 0 ? (
        <Button onClick={() => void createSelected()}>
          {t("memories.ai.createSelected")}
        </Button>
      ) : null}
    </>
  );

  return (
    <>
      <div className="detail-toolbar" role="group" aria-label={t("memories.ai.title")}>
        <Button variant="ghost" onClick={() => void start("enrich")}>
          {t("memories.ai.improve")}
        </Button>
        <Button variant="ghost" onClick={() => void start("summarize")}>
          {t("memories.ai.summarize")}
        </Button>
        <Button variant="ghost" onClick={() => void start("extract")}>
          {t("memories.ai.extract")}
        </Button>
      </div>

      <Dialog
        open={open}
        title={title}
        description={status?.available ? t("memories.ai.model", { model: status.model }) : undefined}
        onClose={() => setOpen(false)}
        footer={footer}
        busy={loading}
        size="large"
      >
        <div className="detail-stack">
          <Notice>{t("memories.ai.reviewNotice")}</Notice>
          {loading ? <p className="muted">{t("memories.ai.running")}</p> : null}
          {error ? <ErrorBanner message={error} /> : null}
          {notice ? <Notice tone="good">{notice}</Notice> : null}

          {enrichment ? (
            <>
              <div className="detail-section">
                <h3 className="section-title">{t("memories.ai.improvedContent")}</h3>
                <textarea
                  className="input"
                  rows={5}
                  value={editedContent}
                  onChange={(event) => setEditedContent(event.target.value)}
                  aria-label={t("memories.ai.improvedContent")}
                />
              </div>
              {enrichment.summary ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.summary")}</h3>
                  <p>{enrichment.summary}</p>
                </div>
              ) : null}
              {enrichment.suggestedKind ? (
                <p className="muted">
                  {t("memories.ai.kindHint", { kind: enrichment.suggestedKind })}
                </p>
              ) : null}
              {enrichment.suggestedTags.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.suggestedTags")}</h3>
                  <div className="badge-row">
                    {enrichment.suggestedTags.map((tag) => (
                      <Badge key={tag} tone="info">
                        {tag}
                      </Badge>
                    ))}
                  </div>
                  <label className="checkbox-row">
                    <input
                      type="checkbox"
                      checked={includeTags}
                      onChange={(event) => setIncludeTags(event.target.checked)}
                    />
                    {t("memories.ai.addTags")}
                  </label>
                </div>
              ) : null}
              {enrichment.entities.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.entities")}</h3>
                  <div className="badge-row">
                    {enrichment.entities.map((entity) => (
                      <Badge key={entity.name}>
                        {entity.name} · {entity.entityType}
                      </Badge>
                    ))}
                  </div>
                </div>
              ) : null}
              {enrichment.keyFacts.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.keyFacts")}</h3>
                  <ul className="list">
                    {enrichment.keyFacts.map((fact, index) => (
                      <li className="list-item" key={index}>
                        <Fact fact={fact} />
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
              {enrichment.missingContext.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.missingContext")}</h3>
                  <ul className="list">
                    {enrichment.missingContext.map((question) => (
                      <li className="list-item" key={question}>
                        {question}
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
              {enrichment.possibleDuplicates.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.overlap")}</h3>
                  <ul className="list">
                    {enrichment.possibleDuplicates.map((duplicate) => (
                      <li className="list-item" key={duplicate.memoryId}>
                        <div className="mono small">{duplicate.memoryId}</div>
                        <div>{duplicate.content}</div>
                        <div className="muted small">{duplicate.overlap}</div>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
            </>
          ) : null}

          {summary ? (
            <>
              <div className="detail-section">
                <h3 className="section-title">{t("memories.ai.summary")}</h3>
                <p>{summary.summary}</p>
                <p className="muted small">
                  {t("memories.ai.coverage", {
                    included: summary.includedIds.length,
                    omitted: summary.omittedIds.length,
                    truncated: summary.truncatedIds.length,
                  })}
                </p>
              </div>
            </>
          ) : null}

          {extraction ? (
            <>
              {extraction.summary ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.summary")}</h3>
                  <p>{extraction.summary}</p>
                </div>
              ) : null}
              {extraction.keyFacts.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.keyFacts")}</h3>
                  <ul className="list">
                    {extraction.keyFacts.map((fact, index) => (
                      <li className="list-item" key={index}>
                        <Fact fact={fact} />
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
              {extraction.entities.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.entities")}</h3>
                  <div className="badge-row">
                    {extraction.entities.map((entity) => (
                      <Badge key={entity.name}>
                        {entity.name} · {entity.entityType}
                      </Badge>
                    ))}
                  </div>
                </div>
              ) : null}
              {extraction.concepts.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.concepts")}</h3>
                  <div className="badge-row">
                    {extraction.concepts.map((concept) => (
                      <Badge key={concept} tone="info">
                        {concept}
                      </Badge>
                    ))}
                  </div>
                </div>
              ) : null}
              {extraction.relationships.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.relationships")}</h3>
                  <ul className="list">
                    {extraction.relationships.map((relationship, index) => (
                      <li className="list-item" key={index}>
                        {relationship.from} → {relationship.to}{" "}
                        <span className="muted">({relationship.relation})</span>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
              {extraction.suggestedMemories.length > 0 ? (
                <div className="detail-section">
                  <h3 className="section-title">{t("memories.ai.suggestedMemories")}</h3>
                  <p className="muted small">{t("memories.ai.extractHint")}</p>
                  <ul className="list">
                    {extraction.suggestedMemories.map((suggestion, index) => (
                      <li className="list-item" key={index}>
                        <label className="checkbox-row">
                          <input
                            type="checkbox"
                            checked={selectedSuggestions.has(index)}
                            onChange={() => toggleSuggestion(index)}
                          />
                          <Badge tone="info">
                            {t(`memoryKind.${suggestion.kind}`)}
                          </Badge>
                          {suggestion.content}
                        </label>
                        {suggestion.tags.length > 0 ? (
                          <div className="badge-row">
                            {suggestion.tags.map((tag) => (
                              <Badge key={tag}>{tag}</Badge>
                            ))}
                          </div>
                        ) : null}
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
            </>
          ) : null}
        </div>
      </Dialog>
    </>
  );
}

function Fact({ fact }: { fact: AiFact }) {
  const { t } = useI18n();
  return (
    <>
      <div>{fact.statement}</div>
      <div className="badge-row">
        <Badge tone={fact.origin === "source" ? "good" : "warn"}>
          {fact.origin === "source"
            ? t("memories.ai.factSource")
            : t("memories.ai.factModel")}
        </Badge>
      </div>
      {fact.sourceQuote ? <blockquote className="quote">{fact.sourceQuote}</blockquote> : null}
    </>
  );
}

import { useEffect, useMemo, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type {
  EntityCluster,
  GraphNeighborhood,
  Memory,
  MemoryConnection,
  RelatedKnowledgeReport,
} from "../types";
import { Badge, Button, Card, EmptyState, ErrorBanner, Loading } from "../components/ui";
import { RelatedKnowledgeList } from "../components/RelatedKnowledgeList";
import { ClaimHistoryPanel } from "../components/ClaimHistoryPanel";
import { EntityReviewPanel } from "../components/EntityReviewPanel";

/**
 * List-based knowledge exploration over the existing entity graph.
 *
 * It reuses the graph, entity and related-knowledge APIs instead of building a
 * second search index. Everything here is read-only; organizing stays in the
 * ordinary memory and organization views.
 */
export default function KnowledgeExplorer({
  onOpenMemory,
}: {
  onOpenMemory?: (id: string) => void;
}) {
  const { t } = useI18n();
  const [clusters, setClusters] = useState<EntityCluster[] | null>(null);
  const [isolated, setIsolated] = useState<Memory[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [selectedEntityId, setSelectedEntityId] = useState<string | null>(null);
  const [entityMemories, setEntityMemories] = useState<Memory[]>([]);
  const [neighborhood, setNeighborhood] = useState<GraphNeighborhood | null>(null);
  const [memoryBusy, setMemoryBusy] = useState(false);
  const [selectedMemory, setSelectedMemory] = useState<Memory | null>(null);
  const [related, setRelated] = useState<RelatedKnowledgeReport | null>(null);
  const [relatedBusy, setRelatedBusy] = useState(false);
  const [relatedChanged, setRelatedChanged] = useState(false);
  const [connection, setConnection] = useState<MemoryConnection | null>(null);
  const [connectionFor, setConnectionFor] = useState<string | null>(null);
  const [entityExhausted, setEntityExhausted] = useState(false);
  const [isolatedExhausted, setIsolatedExhausted] = useState(false);
  const [tab, setTab] = useState<"explore" | "claims" | "entities">("explore");

  useEffect(() => {
    let live = true;
    Promise.all([api.entityClusters(100), api.isolatedMemories(100)])
      .then(([nextClusters, nextIsolated]) => {
        if (!live) return;
        setClusters(nextClusters);
        setIsolated(nextIsolated);
        setIsolatedExhausted(nextIsolated.length < 100);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      });
    return () => {
      live = false;
    };
  }, []);

  useEffect(() => {
    if (!selectedEntityId) {
      setEntityMemories([]);
      setNeighborhood(null);
      setSelectedMemory(null);
      setRelated(null);
      return;
    }
    let live = true;
    setSelectedMemory(null);
    setRelated(null);
    setConnection(null);
    Promise.all([
      api.entityMemories(selectedEntityId, 50),
      api.graph(selectedEntityId, 1),
    ])
      .then(([memories, graph]) => {
        if (!live) return;
        setEntityMemories(memories);
        setEntityExhausted(memories.length < 50);
        setNeighborhood(graph);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      });
    return () => {
      live = false;
    };
  }, [selectedEntityId]);

  useEffect(() => {
    if (!selectedMemory) {
      setRelated(null);
      return;
    }
    let live = true;
    setRelatedBusy(true);
    setRelated(null);
    setRelatedChanged(false);
    setConnection(null);
    setConnectionFor(null);
    api
      .qualityRelatedMemories(selectedMemory.id, 10, 0)
      .then((report) => {
        if (live) setRelated(report);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      })
      .finally(() => {
        if (live) setRelatedBusy(false);
      });
    return () => {
      live = false;
    };
  }, [selectedMemory]);

  async function whyConnected(otherId: string): Promise<void> {
    if (!selectedMemory) return;
    setMemoryBusy(true);
    setError(null);
    try {
      setConnection(
        await api.graphConnection(selectedMemory.id, otherId, 4, 500),
      );
      setConnectionFor(otherId);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setMemoryBusy(false);
    }
  }

  async function loadMoreRelated(): Promise<void> {
    if (!selectedMemory || !related) return;
    setRelatedBusy(true);
    setError(null);
    try {
      const next = await api.qualityRelatedMemories(
        selectedMemory.id,
        10,
        related.nextOffset ?? related.rows.length,
        related.snapshot,
      );
      if (next.changed) {
        setRelated(await api.qualityRelatedMemories(selectedMemory.id, 10, 0));
        setRelatedChanged(true);
      } else {
        setRelated({ ...next, rows: [...related.rows, ...next.rows] });
        setRelatedChanged(false);
      }
    } catch (cause) {
      setError(String(cause));
    } finally {
      setRelatedBusy(false);
    }
  }

  async function loadMoreEntityMemories(): Promise<void> {
    if (!selectedEntityId) return;
    try {
      const next = await api.entityMemories(
        selectedEntityId,
        50,
        entityMemories.length,
      );
      setEntityMemories((current) => [...current, ...next]);
      setEntityExhausted(next.length < 50);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function loadMoreIsolated(): Promise<void> {
    if (!isolated) return;
    try {
      const next = await api.isolatedMemories(100, isolated.length);
      setIsolated((current) => [...(current ?? []), ...next]);
      setIsolatedExhausted(next.length < 100);
    } catch (cause) {
      setError(String(cause));
    }
  }

  const visibleClusters = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    const rows = clusters ?? [];
    return needle
      ? rows.filter((row) => row.entity.name.toLowerCase().includes(needle))
      : rows;
  }, [clusters, filter]);

  return (
    <Card title={t("explorer.title")}>
      <p className="muted">{t("explorer.subtitle")}</p>
      {error ? <ErrorBanner message={error} /> : null}

      <div className="row-actions" role="tablist" aria-label={t("explorer.title")}>
        {(["explore", "claims", "entities"] as const).map((id) => (
          <button
            key={id}
            id={`tab-${id}`}
            type="button"
            role="tab"
            aria-selected={tab === id}
            aria-controls={`tabpanel-${id}`}
            className={`button button-${tab === id ? "primary" : "ghost"}`}
            onClick={() => setTab(id)}
          >
            {t(
              id === "explore"
                ? "explorer.tab.explore"
                : id === "claims"
                  ? "explorer.tab.claims"
                  : "explorer.tab.entities",
            )}
          </button>
        ))}
      </div>

      <div
        role="tabpanel"
        id={`tabpanel-${tab}`}
        aria-labelledby={`tab-${tab}`}
      >
        {tab === "claims" ? (
          <ClaimHistoryPanel />
        ) : tab === "entities" ? (
          <EntityReviewPanel />
        ) : (
          <div className="detail-stack">
        <section className="detail-section">
          <h3 className="section-title">{t("explorer.entities")}</h3>
          <input
            type="text"
            value={filter}
            placeholder={t("explorer.searchEntities")}
            aria-label={t("explorer.searchEntities")}
            onChange={(event) => setFilter(event.target.value)}
          />
          {!clusters ? (
            <Loading label={t("explorer.loading")} />
          ) : visibleClusters.length === 0 ? (
            <EmptyState title={t("explorer.noEntities")} />
          ) : (
            <ul className="list">
              {visibleClusters.map((row) => (
                <li key={row.entity.id}>
                  <div className="row-actions">
                    <Button
                      variant={selectedEntityId === row.entity.id ? "primary" : "ghost"}
                      onClick={() => setSelectedEntityId(row.entity.id)}
                    >
                      {row.entity.name}
                    </Button>
                    <Badge tone="neutral">{row.entity.entity_type}</Badge>
                    <span className="muted small">
                      {t("explorer.memoryCount", {
                        count: String(row.memory_count),
                      })}
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>

        {selectedEntityId ? (
          <section className="detail-section">
            <h3 className="section-title">{t("explorer.entityMemories")}</h3>
            {neighborhood && neighborhood.entities.length > 1 ? (
              <div className="row-actions">
                <span className="muted small">{t("explorer.relatedEntities")}:</span>
                {neighborhood.entities
                  .filter((entity) => entity.id !== selectedEntityId)
                  .slice(0, 12)
                  .map((entity) => (
                    <Button
                      key={entity.id}
                      variant="ghost"
                      onClick={() => setSelectedEntityId(entity.id)}
                    >
                      {entity.name}
                    </Button>
                  ))}
              </div>
            ) : null}
            {entityMemories.length === 0 ? (
              <p className="muted small">{t("explorer.noEntityMemories")}</p>
            ) : (
              <ul className="list">
                {entityMemories.map((memory) => (
                  <li key={memory.id}>
                    <div className="row-actions">
                      <Badge tone="neutral">{memory.kind}</Badge>
                      <code>{memory.id.slice(0, 8)}</code>
                      <Button
                        variant={selectedMemory?.id === memory.id ? "primary" : "ghost"}
                        onClick={() => setSelectedMemory(memory)}
                      >
                        {t("explorer.inspect")}
                      </Button>
                      {onOpenMemory ? (
                        <Button variant="ghost" onClick={() => onOpenMemory(memory.id)}>
                          {t("explorer.openMemory")}
                        </Button>
                      ) : null}
                    </div>
                    <p className="muted small">{memory.content.slice(0, 140)}</p>
                  </li>
                ))}
              </ul>
            )}
            {entityMemories.length > 0 && !entityExhausted ? (
              <Button variant="ghost" onClick={() => void loadMoreEntityMemories()}>
                {t("explorer.showMoreMemories")}
              </Button>
            ) : null}
          </section>
        ) : (
          <p className="muted small">{t("explorer.selectEntity")}</p>
        )}

        {selectedMemory ? (
          <section className="detail-section">
            <h3 className="section-title">
              {t("explorer.relatedTo")} {selectedMemory.id.slice(0, 8)}
            </h3>
            {relatedBusy ? <Loading label={t("quality.relatedLoading")} /> : null}
            {related ? (
              <>
                <RelatedKnowledgeList
                  rows={related.rows}
                  onOpenMemory={onOpenMemory}
                />
                <div className="row-actions">
                  {related.rows.slice(0, 8).map((row) => (
                    <Button
                      key={`why-${row.memoryId}`}
                      variant="ghost"
                      disabled={memoryBusy}
                      onClick={() => void whyConnected(row.memoryId)}
                    >
                      {t("explorer.whyConnected")} {row.memoryId.slice(0, 8)}
                    </Button>
                  ))}
                </div>
                {related.bounded ? (
                  <p className="muted small">
                    {t("quality.relatedBounded", {
                      scanned: String(related.scanned),
                    })}{" "}
                    {t("quality.relatedCoverage", {
                      scanned: String(related.scanned),
                      available: String(related.available ?? related.scanned),
                      omitted: String(related.omitted ?? 0),
                      limit: String(related.scanLimit ?? related.scanned),
                    })}
                  </p>
                ) : null}
                {relatedChanged ? (
                  <p className="muted small">{t("quality.relatedChanged")}</p>
                ) : null}
                {(related.nextOffset ?? null) !== null ? (
                  <Button
                    variant="ghost"
                    disabled={relatedBusy}
                    onClick={() => void loadMoreRelated()}
                  >
                    {t("quality.showMoreRelated")}
                  </Button>
                ) : null}
              </>
            ) : null}
            {connection && connectionFor ? (
              <div className="stack-tight">
                <p className="muted small">
                  {t("explorer.connectionPath")} {connectionFor.slice(0, 8)}
                </p>
                {connection.found ? (
                  <ol className="list">
                    {connection.path.map((step, index) => (
                      <li key={`${step.node}-${step.id}-${index}`} className="muted small">
                        <Badge tone="neutral">
                          {step.node === "memory"
                            ? t("explorer.memory")
                            : t("explorer.entity")}
                        </Badge>{" "}
                        {step.label}
                        {step.via ? (
                          <span className="muted small"> — {step.via.detail}</span>
                        ) : null}
                      </li>
                    ))}
                  </ol>
                ) : (
                  <p className="muted small">{t("explorer.noConnection")}</p>
                )}
                {connection.shared_entities.length > 0 ? (
                  <p className="muted small">
                    {t("explorer.sharedEntities")}:{" "}
                    {connection.shared_entities.join(", ")}
                  </p>
                ) : null}
                {connection.bounded ? (
                  <p className="muted small">{t("explorer.connectionBounded")}</p>
                ) : null}
                {(connection.notes ?? []).map((note) => (
                  <p key={note} className="muted small">
                    {note}
                  </p>
                ))}
              </div>
            ) : null}
          </section>
        ) : null}

        <section className="detail-section">
          <h3 className="section-title">{t("explorer.isolated")}</h3>
          <p className="muted small">{t("explorer.isolatedHint")}</p>
          {!isolated ? (
            <Loading label={t("explorer.loading")} />
          ) : isolated.length === 0 ? (
            <p className="muted small">{t("explorer.noIsolated")}</p>
          ) : (
            <ul className="list">
              {isolated.map((memory) => (
                <li key={memory.id}>
                  <div className="row-actions">
                    <Badge tone="neutral">{memory.kind}</Badge>
                    <code>{memory.id.slice(0, 8)}</code>
                    {onOpenMemory ? (
                      <Button variant="ghost" onClick={() => onOpenMemory(memory.id)}>
                        {t("explorer.openMemory")}
                      </Button>
                    ) : null}
                  </div>
                  <p className="muted small">{memory.content.slice(0, 140)}</p>
                </li>
              ))}
            </ul>
          )}
          {isolated && isolated.length > 0 && !isolatedExhausted ? (
            <Button variant="ghost" onClick={() => void loadMoreIsolated()}>
              {t("explorer.showMoreMemories")}
            </Button>
          ) : null}
        </section>
          </div>
        )}
      </div>
    </Card>
  );
}

import { useEffect, useMemo, useState } from "react";
import type { FormEvent } from "react";
import { api } from "../api";
import type { Entity, GraphNeighborhood, Relationship } from "../types";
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

const CANVAS = 400;
const RADIUS = 145;
const DEPTHS = [1, 2, 3];

type Point = { x: number; y: number };

// Deterministic layout: the root sits in the center, every other node on a
// circle in the order the backend returned it. Cycles are irrelevant here
// because layout never follows edges.
function layout(entities: Entity[], rootId: string): Map<string, Point> {
  const positions = new Map<string, Point>();
  const unique = Array.from(
    new Map(entities.map((entity) => [entity.id, entity])).values(),
  );
  const hasRoot = unique.some((entity) => entity.id === rootId);
  const ring = unique.filter((entity) => entity.id !== rootId);
  if (hasRoot) positions.set(rootId, { x: CANVAS / 2, y: CANVAS / 2 });
  ring.forEach((entity, index) => {
    const angle =
      (2 * Math.PI * index) / Math.max(ring.length, 1) - Math.PI / 2;
    positions.set(entity.id, {
      x: CANVAS / 2 + RADIUS * Math.cos(angle),
      y: CANVAS / 2 + RADIUS * Math.sin(angle),
    });
  });
  return positions;
}

export default function GraphViewer() {
  const [entities, setEntities] = useState<Entity[]>([]);
  const [entitiesLoading, setEntitiesLoading] = useState(true);
  const [entitiesError, setEntitiesError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const [depth, setDepth] = useState(2);
  const [graph, setGraph] = useState<GraphNeighborhood | null>(null);
  const [relationships, setRelationships] = useState<Relationship[]>([]);
  const [graphLoading, setGraphLoading] = useState(false);
  const [graphError, setGraphError] = useState<string | null>(null);

  const [resolveName, setResolveName] = useState("");
  const [resolveType, setResolveType] = useState("");
  const [resolving, setResolving] = useState(false);
  const [resolveError, setResolveError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setEntitiesLoading(true);
    setEntitiesError(null);
    api
      .listEntities(100, 0)
      .then((list) => {
        if (cancelled) return;
        setEntities(list);
        setSelectedId((current) => current ?? list[0]?.id ?? null);
      })
      .catch((error: unknown) => {
        if (!cancelled) setEntitiesError(String(error));
      })
      .finally(() => {
        if (!cancelled) setEntitiesLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!selectedId) {
      setGraph(null);
      setRelationships([]);
      return;
    }
    let cancelled = false;
    setGraphLoading(true);
    setGraphError(null);
    Promise.all([api.graph(selectedId, depth), api.relationships(selectedId)])
      .then(([neighborhood, relations]) => {
        if (cancelled) return;
        setGraph(neighborhood);
        setRelationships(relations);
      })
      .catch((error: unknown) => {
        if (!cancelled) setGraphError(String(error));
      })
      .finally(() => {
        if (!cancelled) setGraphLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [selectedId, depth]);

  const names = useMemo(() => {
    const map = new Map<string, string>();
    entities.forEach((entity) => map.set(entity.id, entity.name));
    graph?.entities.forEach((entity) => map.set(entity.id, entity.name));
    return map;
  }, [entities, graph]);

  const graphNodes = useMemo(
    () =>
      graph
        ? Array.from(
            new Map(graph.entities.map((entity) => [entity.id, entity])).values(),
          )
        : [],
    [graph],
  );

  const positions = useMemo(
    () => (graph ? layout(graph.entities, graph.root) : new Map<string, Point>()),
    [graph],
  );

  const selected =
    entities.find((entity) => entity.id === selectedId) ??
    graph?.entities.find((entity) => entity.id === selectedId) ??
    null;

  async function handleResolve(event: FormEvent) {
    event.preventDefault();
    const name = resolveName.trim();
    const entityType = resolveType.trim();
    if (!name || !entityType) return;
    setResolving(true);
    setResolveError(null);
    try {
      const entity = await api.resolveEntity(name, entityType);
      setEntities((current) =>
        current.some((item) => item.id === entity.id)
          ? current
          : [entity, ...current],
      );
      setSelectedId(entity.id);
      setResolveName("");
    } catch (error) {
      setResolveError(String(error));
    } finally {
      setResolving(false);
    }
  }

  return (
    <>
      <PageHeader
        title="Knowledge Graph"
        subtitle="Explore entities, relationships and neighborhoods."
      />
      <div className="split-wide">
        <div className="stack">
          <Card title="Entities" actions={<Badge>{entities.length}</Badge>}>
            {entitiesLoading ? <Loading label="Loading entities…" /> : null}
            {entitiesError ? <ErrorBanner message={entitiesError} /> : null}
            {!entitiesLoading && !entitiesError && entities.length === 0 ? (
              <EmptyState
                title="No entities yet"
                description="Resolve an entity below to create one."
              />
            ) : null}
            <div className="entity-list">
              {entities.map((entity) => (
                <button
                  key={entity.id}
                  type="button"
                  className={`entity-item${entity.id === selectedId ? " active" : ""}`}
                  onClick={() => setSelectedId(entity.id)}
                >
                  <span>{entity.name}</span>
                  <Badge tone="neutral">{entity.entity_type}</Badge>
                </button>
              ))}
            </div>
          </Card>

          <Card title="Resolve entity">
            <form className="toolbar" onSubmit={handleResolve}>
              <Field label="Name">
                <input
                  value={resolveName}
                  onChange={(event) => setResolveName(event.target.value)}
                  placeholder="e.g. KHEMNORA"
                />
              </Field>
              <Field label="Type">
                <input
                  value={resolveType}
                  onChange={(event) => setResolveType(event.target.value)}
                  placeholder="e.g. project"
                />
              </Field>
              <Button
                type="submit"
                disabled={resolving || !resolveName.trim() || !resolveType.trim()}
              >
                {resolving ? "Resolving…" : "Resolve"}
              </Button>
            </form>
            {resolveError ? <ErrorBanner message={resolveError} /> : null}
          </Card>
        </div>

        <div className="stack">
          {selected ? (
            <Card title="Entity detail">
              <dl className="kv">
                <dt>Name</dt>
                <dd>{selected.name}</dd>
                <dt>Type</dt>
                <dd>{selected.entity_type}</dd>
                <dt>Description</dt>
                <dd>{selected.description ?? "—"}</dd>
                <dt>Aliases</dt>
                <dd>{selected.aliases.length ? selected.aliases.join(", ") : "—"}</dd>
                <dt>ID</dt>
                <dd className="mono">{selected.id}</dd>
              </dl>
            </Card>
          ) : null}

          <Card title="Neighborhood">
            <div className="filter-row">
              <Field label="Depth">
                <select
                  value={depth}
                  onChange={(event) => setDepth(Number(event.target.value))}
                  disabled={graphLoading}
                >
                  {DEPTHS.map((value) => (
                    <option key={value} value={value}>
                      {value}
                    </option>
                  ))}
                </select>
              </Field>
            </div>
            {graphLoading ? <Loading label="Loading graph…" /> : null}
            {graphError ? <ErrorBanner message={graphError} /> : null}
            {!graphLoading && !graphError && !selectedId ? (
              <EmptyState
                title="Select an entity"
                description="Pick an entity to see its neighborhood."
              />
            ) : null}
            {!graphLoading && !graphError && graph && graphNodes.length === 0 ? (
              <EmptyState
                title="No neighborhood"
                description="This entity has no connected entities yet."
              />
            ) : null}
            {!graphLoading && !graphError && graph && graphNodes.length > 0 ? (
              <div className="graph-canvas">
                <svg
                  className="graph-svg"
                  viewBox={`0 0 ${CANVAS} ${CANVAS}`}
                  role="img"
                  aria-label="Entity neighborhood graph"
                >
                  {graph.relationships.map((relation) => {
                    const from = positions.get(relation.from_entity_id);
                    const to = positions.get(relation.to_entity_id);
                    if (!from || !to) return null;
                    return (
                      <g key={relation.id}>
                        <line
                          className="graph-edge"
                          x1={from.x}
                          y1={from.y}
                          x2={to.x}
                          y2={to.y}
                        />
                        <text
                          className="graph-edge-label"
                          x={(from.x + to.x) / 2}
                          y={(from.y + to.y) / 2}
                          textAnchor="middle"
                        >
                          {relation.relation_type}
                        </text>
                      </g>
                    );
                  })}
                  {graphNodes.map((entity) => {
                    const position = positions.get(entity.id);
                    if (!position) return null;
                    const isRoot = entity.id === graph.root;
                    return (
                      <g
                        key={entity.id}
                        className={`graph-node${isRoot ? " root" : ""}`}
                        role="button"
                        tabIndex={0}
                        onClick={() => setSelectedId(entity.id)}
                        onKeyDown={(event) => {
                          if (event.key === "Enter" || event.key === " ") {
                            setSelectedId(entity.id);
                          }
                        }}
                      >
                        <circle
                          cx={position.x}
                          cy={position.y}
                          r={isRoot ? 20 : 14}
                        />
                        <text
                          x={position.x}
                          y={position.y + (isRoot ? 33 : 27)}
                          textAnchor="middle"
                        >
                          {entity.name}
                        </text>
                      </g>
                    );
                  })}
                </svg>
              </div>
            ) : null}
          </Card>

          <Card
            title="Relationships"
            actions={
              selected ? <Badge tone="info">{relationships.length}</Badge> : undefined
            }
          >
            {!selected ? (
              <EmptyState
                title="Select an entity"
                description="Relationships are listed for the selected entity."
              />
            ) : graphLoading ? (
              <Loading label="Loading relationships…" />
            ) : graphError ? (
              <ErrorBanner message={graphError} />
            ) : relationships.length === 0 ? (
              <EmptyState
                title="No relationships"
                description="Nothing is linked to this entity yet."
              />
            ) : (
              <table className="table">
                <thead>
                  <tr>
                    <th>Relation</th>
                    <th>From</th>
                    <th>To</th>
                    <th>Confidence</th>
                    <th>Valid</th>
                  </tr>
                </thead>
                <tbody>
                  {relationships.map((relation) => (
                    <tr key={relation.id}>
                      <td>{relation.relation_type}</td>
                      <td>
                        {names.get(relation.from_entity_id) ??
                          relation.from_entity_id}
                      </td>
                      <td>
                        {names.get(relation.to_entity_id) ?? relation.to_entity_id}
                      </td>
                      <td>{relation.confidence.toFixed(2)}</td>
                      <td className="muted">
                        {relation.valid_from ?? "…"} → {relation.valid_to ?? "now"}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </Card>
        </div>
      </div>
    </>
  );
}

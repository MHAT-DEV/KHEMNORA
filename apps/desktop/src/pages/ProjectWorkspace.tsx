import { useState } from "react";
import type { FormEvent } from "react";
import { api } from "../api";
import type { AssembledContext, Entity, Memory } from "../types";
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

export default function ProjectWorkspace() {
  const [tag, setTag] = useState("");
  const [entityId, setEntityId] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [memories, setMemories] = useState<Memory[]>([]);
  const [context, setContext] = useState<AssembledContext | null>(null);
  const [loaded, setLoaded] = useState(false);

  const [linkName, setLinkName] = useState("");
  const [linkType, setLinkType] = useState("project");
  const [linking, setLinking] = useState(false);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [linkedEntity, setLinkedEntity] = useState<Entity | null>(null);

  const canLoad = tag.trim() !== "" || entityId.trim() !== "";

  async function loadProject() {
    const trimmedTag = tag.trim();
    const trimmedEntity = entityId.trim();
    if (!trimmedTag && !trimmedEntity) return;
    setLoading(true);
    setError(null);
    try {
      const task = `Project context${
        trimmedTag ? ` for #${trimmedTag}` : ""
      }${trimmedEntity ? ` (entity ${trimmedEntity})` : ""}`;
      const [memoryList, assembled] = await Promise.all([
        trimmedTag
          ? api.listMemories({
              tag: trimmedTag,
              includeArchived: false,
              limit: 50,
              offset: 0,
            })
          : Promise.resolve<Memory[]>([]),
        api.assembleContext({ task, includeSources: true }),
      ]);
      setMemories(memoryList);
      setContext(assembled);
      setLoaded(true);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }

  async function linkEntity(event: FormEvent) {
    event.preventDefault();
    const name = linkName.trim();
    const type = linkType.trim();
    if (!name || !type) return;
    setLinking(true);
    setLinkError(null);
    try {
      const entity = await api.resolveEntity(name, type);
      setLinkedEntity(entity);
      setLinkName("");
    } catch (err) {
      setLinkError(String(err));
    } finally {
      setLinking(false);
    }
  }

  return (
    <>
      <PageHeader
        title="Projects"
        subtitle="Project-scoped memories, entities and context."
      />

      <div className="split-wide">
        <div className="stack">
          <Card title="Project scope">
            <Field label="Tag" hint="Scope memories by tag">
              <input
                value={tag}
                onChange={(event) => setTag(event.target.value)}
                placeholder="e.g. khemnora"
              />
            </Field>
            <Field label="Entity ID" hint="Scope the assembled context">
              <input
                className="mono"
                value={entityId}
                onChange={(event) => setEntityId(event.target.value)}
                placeholder="ent_…"
              />
            </Field>
            <div className="pill-row">
              <Button onClick={loadProject} disabled={loading || !canLoad}>
                {loading ? "Loading…" : "Load project"}
              </Button>
            </div>
            {error ? <ErrorBanner message={error} /> : null}
          </Card>

          <Card title="Entity linking">
            <form className="stack" onSubmit={linkEntity}>
              <Field label="Entity name">
                <input
                  value={linkName}
                  onChange={(event) => setLinkName(event.target.value)}
                  placeholder="e.g. Memory Engine"
                />
              </Field>
              <Field label="Entity type">
                <input
                  value={linkType}
                  onChange={(event) => setLinkType(event.target.value)}
                  placeholder="e.g. system"
                />
              </Field>
              <div className="pill-row">
                <Button
                  type="submit"
                  disabled={linking || !linkName.trim() || !linkType.trim()}
                >
                  {linking ? "Resolving…" : "Resolve & link"}
                </Button>
                {linkedEntity ? (
                  <Button
                    variant="ghost"
                    onClick={() => setEntityId(linkedEntity.id)}
                  >
                    Use as scope
                  </Button>
                ) : null}
              </div>
            </form>
            {linkError ? <ErrorBanner message={linkError} /> : null}
            {linkedEntity ? (
              <dl className="kv">
                <dt>Name</dt>
                <dd>{linkedEntity.name}</dd>
                <dt>Type</dt>
                <dd>{linkedEntity.entity_type}</dd>
                <dt>ID</dt>
                <dd className="mono">{linkedEntity.id}</dd>
                <dt>Aliases</dt>
                <dd>
                  {linkedEntity.aliases.length
                    ? linkedEntity.aliases.join(", ")
                    : "—"}
                </dd>
              </dl>
            ) : (
              <p className="muted">
                Resolve an entity to link it to this project view.
              </p>
            )}
          </Card>
        </div>

        <div className="stack">
          <Card title="Assembled project context">
            {!loaded && !loading ? (
              <EmptyState
                title="No project loaded"
                description="Set a tag or entity id and load the project."
              />
            ) : null}
            {loading ? <Loading label="Assembling project context…" /> : null}
            {context ? (
              <div className="stack">
                <div className="pill-row">
                  <span className="mono">
                    {context.tokens_used} / {context.token_budget} tokens
                  </span>
                  <Badge tone="info">{context.memories_included} memories</Badge>
                  <Badge tone="neutral">
                    {context.sources_included} sources
                  </Badge>
                </div>
                {context.sections.length === 0 ? (
                  <EmptyState title="No sections" />
                ) : (
                  <div className="list">
                    {context.sections.map((section, index) => (
                      <div
                        className="section-block"
                        key={`${section.label}-${index}`}
                      >
                        <div className="section-head">
                          <strong>{section.label}</strong>
                          <Badge tone="neutral">{section.tokens} tokens</Badge>
                          {section.truncated ? (
                            <Badge tone="warn">truncated</Badge>
                          ) : null}
                        </div>
                        <div className="section-content">{section.content}</div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            ) : null}
          </Card>

          <Card
            title="Project memories"
            actions={<Badge tone="info">{memories.length}</Badge>}
          >
            {loaded && memories.length === 0 ? (
              <EmptyState
                title="No memories for this tag"
                description="Try another tag or include archived memories elsewhere."
              />
            ) : null}
            <div className="list">
              {memories.map((memory) => (
                <div className="list-item" key={memory.id}>
                  <div className="pill-row">
                    <Badge tone="info">{memory.kind}</Badge>
                    <Badge tone="neutral">{memory.verification}</Badge>
                    <span className="muted">
                      {new Date(memory.created_at).toLocaleDateString()}
                    </span>
                  </div>
                  <div className="snippet">{memory.content}</div>
                  {memory.tags.length ? (
                    <div className="pill-row">
                      {memory.tags.map((item) => (
                        <Badge key={item} tone="neutral">
                          #{item}
                        </Badge>
                      ))}
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          </Card>
        </div>
      </div>
    </>
  );
}

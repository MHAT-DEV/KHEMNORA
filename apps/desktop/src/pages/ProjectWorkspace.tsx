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
import { useI18n } from "../i18n";
import "./workspace.css";

export default function ProjectWorkspace() {
  const { t, tp, date } = useI18n();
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
        api.assembleContext({
          task,
          includeSources: true,
          tag: trimmedTag || null,
          entityId: trimmedEntity || null,
        }),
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
        title={t("projects.title")}
        subtitle={t("projects.subtitle")}
      />

      <div className="split-wide">
        <div className="stack">
          <Card title={t("projects.scope.title")}>
            <Field label={t("common.tag")} hint={t("projects.scope.tagHint")}>
              <input
                value={tag}
                onChange={(event) => setTag(event.target.value)}
                placeholder={t("projects.scope.tagPlaceholder")}
              />
            </Field>
            <Field
              label={t("projects.scope.entityId")}
              hint={t("projects.scope.entityIdHint")}
            >
              <input
                className="mono"
                value={entityId}
                onChange={(event) => setEntityId(event.target.value)}
                placeholder="ent_…"
              />
            </Field>
            <div className="pill-row">
              <Button onClick={loadProject} disabled={loading || !canLoad}>
                {loading ? t("common.loading") : t("projects.scope.load")}
              </Button>
            </div>
            {error ? <ErrorBanner message={error} /> : null}
          </Card>

          <Card title={t("projects.linking.title")}>
            <form className="stack" onSubmit={linkEntity}>
              <Field label={t("projects.linking.name")}>
                <input
                  value={linkName}
                  onChange={(event) => setLinkName(event.target.value)}
                  placeholder={t("projects.linking.namePlaceholder")}
                />
              </Field>
              <Field label={t("projects.linking.type")}>
                <input
                  value={linkType}
                  onChange={(event) => setLinkType(event.target.value)}
                  placeholder={t("projects.linking.typePlaceholder")}
                />
              </Field>
              <div className="pill-row">
                <Button
                  type="submit"
                  disabled={linking || !linkName.trim() || !linkType.trim()}
                >
                  {linking
                    ? t("projects.linking.resolving")
                    : t("projects.linking.submit")}
                </Button>
                {linkedEntity ? (
                  <Button
                    variant="ghost"
                    onClick={() => setEntityId(linkedEntity.id)}
                  >
                    {t("projects.linking.useAsScope")}
                  </Button>
                ) : null}
              </div>
            </form>
            {linkError ? <ErrorBanner message={linkError} /> : null}
            {linkedEntity ? (
              <dl className="kv">
                <dt>{t("common.name")}</dt>
                <dd>{linkedEntity.name}</dd>
                <dt>{t("common.type")}</dt>
                <dd>{linkedEntity.entity_type}</dd>
                <dt>{t("common.id")}</dt>
                <dd className="mono">{linkedEntity.id}</dd>
                <dt>{t("common.aliases")}</dt>
                <dd>
                  {linkedEntity.aliases.length
                    ? linkedEntity.aliases.join(", ")
                    : t("common.notAvailable")}
                </dd>
              </dl>
            ) : (
              <p className="muted">{t("projects.linking.hint")}</p>
            )}
          </Card>
        </div>

        <div className="stack">
          <Card title={t("projects.context.title")}>
            {!loaded && !loading ? (
              <EmptyState
                title={t("projects.context.emptyTitle")}
                description={t("projects.context.emptyDescription")}
              />
            ) : null}
            {loading ? <Loading label={t("projects.context.loading")} /> : null}
            {context ? (
              <div className="stack">
                <div className="pill-row">
                  <span className="mono">
                    {t("projects.context.tokenUsage", {
                      used: context.tokens_used,
                      budget: context.token_budget,
                    })}
                  </span>
                  <Badge tone="info">
                    {tp("common.memoryCount", context.memories_included)}
                  </Badge>
                  <Badge tone="neutral">
                    {tp("common.sourceCount", context.sources_included)}
                  </Badge>
                </div>
                {context.sections.length === 0 ? (
                  <EmptyState title={t("projects.context.noSections")} />
                ) : (
                  <div className="list">
                    {context.sections.map((section, index) => (
                      <div
                        className="section-block"
                        key={`${section.label}-${index}`}
                      >
                        <div className="section-head">
                          <strong>{section.label}</strong>
                          <Badge tone="neutral">
                            {tp("common.tokenCount", section.tokens)}
                          </Badge>
                          {section.truncated ? (
                            <Badge tone="warn">{t("common.truncated")}</Badge>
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
            title={t("projects.memories.title")}
            actions={<Badge tone="info">{memories.length}</Badge>}
          >
            {loaded && memories.length === 0 ? (
              <EmptyState
                title={t("projects.memories.emptyTitle")}
                description={t("projects.memories.emptyDescription")}
              />
            ) : null}
            <div className="list">
              {memories.map((memory) => (
                <div className="list-item" key={memory.id}>
                  <div className="pill-row">
                    <Badge tone="info">{memory.kind}</Badge>
                    <Badge tone="neutral">{memory.verification}</Badge>
                    <span className="muted">{date(memory.created_at)}</span>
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

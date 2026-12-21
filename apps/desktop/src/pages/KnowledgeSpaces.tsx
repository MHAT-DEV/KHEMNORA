import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { useEventVersion } from "../events";
import { useOrganizationData } from "../organization";
import { mutations } from "../mutations";
import type {
  Collection,
  CollectionItems,
  Document,
  Memory,
  MemoryDetail,
} from "../types";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  ErrorBanner,
  Field,
  Loading,
} from "../components/ui";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { Dialog } from "../components/Dialog";
import { shortId } from "../components/format";
import {
  OrganizationTree,
  type OrganizationSelection,
} from "../components/OrganizationTree";
import { Pagination } from "../components/Pagination";
import { SidePanel } from "../components/SidePanel";
import { TagList } from "../components/TagInput";
import { TagManager } from "../components/TagManager";
import { useToast } from "../components/Toast";
import { useI18n } from "../i18n";

const PAGE_SIZE = 25;

type ItemDetail =
  | { kind: "memory"; detail: MemoryDetail }
  | { kind: "document"; document: Document };

// ------------------------------------------------------------------ contents

function CollectionContents({ collection }: { collection: Collection }) {
  const { t, date } = useI18n();
  const toast = useToast();
  const [offset, setOffset] = useState(0);
  const [data, setData] = useState<CollectionItems | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [detail, setDetail] = useState<ItemDetail | null>(null);
  const [detailId, setDetailId] = useState<string | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const [candidates, setCandidates] = useState<Memory[]>([]);
  const [candidatesError, setCandidatesError] = useState<string | null>(null);
  const [candidateId, setCandidateId] = useState<string>("");
  const [makePrimary, setMakePrimary] = useState(false);

  const version = useEventVersion({
    resources: ["organization", "memory", "document", "vault"],
  });

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setData(await api.collectionItems(collection.id, PAGE_SIZE, offset));
      setError(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [collection.id, offset]);

  useEffect(() => {
    void load();
    setSelected(new Set());
  }, [load, version]);

  async function openDetail(itemKind: string, itemId: string) {
    setDetailId(itemId);
    setDetail(null);
    setDetailError(null);
    setDetailLoading(true);
    try {
      if (itemKind === "memory") {
        setDetail({ kind: "memory", detail: await api.getMemory(itemId) });
      } else {
        const document = await api.getDocument(itemId);
        if (!document) throw new Error(t("knowledge.detail.notFoundError"));
        setDetail({ kind: "document", document });
      }
    } catch (err) {
      setDetailError(String(err));
    } finally {
      setDetailLoading(false);
    }
  }

  function toggle(id: string) {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  const items = data?.items ?? [];
  const allSelected = items.length > 0 && items.every((item) => selected.has(item.item_id));
  const selectedItems = items.filter((item) => selected.has(item.item_id));
  const singleSelected = selectedItems.length === 1 ? selectedItems[0] : null;

  async function removeSelected() {
    setBusy(true);
    try {
      for (const item of selectedItems) {
        await mutations.collectionMemberRemove(
          collection.id,
          item.item_kind,
          item.item_id,
        );
      }
      toast.notify({ tone: "success", message: t("org.removed") });
      setConfirmRemove(false);
      setSelected(new Set());
      await load();
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  async function setPrimary() {
    if (!singleSelected) return;
    setBusy(true);
    try {
      await mutations.collectionPrimarySet(
        singleSelected.item_kind,
        singleSelected.item_id,
        collection.id,
      );
      toast.notify({ tone: "success", message: t("org.primarySet") });
      await load();
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  async function openAdd() {
    setAddOpen(true);
    setCandidatesError(null);
    try {
      const list = await api.listMemories({
        includeArchived: false,
        limit: 50,
        offset: 0,
      });
      setCandidates(list);
      setCandidateId((current) => current || list[0]?.id || "");
    } catch (err) {
      setCandidatesError(String(err));
    }
  }

  async function addCandidate() {
    if (!candidateId) return;
    setBusy(true);
    try {
      await mutations.collectionMemberAdd(
        collection.id,
        "memory",
        candidateId,
        makePrimary,
      );
      toast.notify({ tone: "success", message: t("org.added") });
      setAddOpen(false);
      setMakePrimary(false);
      await load();
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Card
        title={collection.name}
        actions={
          <div className="pill-row">
            <Badge>{t("org.itemCount", { count: data?.total ?? 0 })}</Badge>
            <Button onClick={() => void openAdd()}>{t("org.addKnowledge")}</Button>
          </div>
        }
      >
        {collection.description ? (
          <p className="muted">{collection.description}</p>
        ) : null}
        {error ? (
          <div className="stack-tight">
            <ErrorBanner message={error} />
            <Button variant="ghost" onClick={() => void load()}>
              {t("common.retry")}
            </Button>
          </div>
        ) : null}
        {loading ? <Loading /> : null}

        {!loading && items.length === 0 ? (
          <EmptyState
            title={t("org.collectionEmpty")}
            description={t("org.collectionEmptyHint")}
          />
        ) : null}

        {items.length > 0 ? (
          <div className="org-item-head">
            <label className="check">
              <input
                type="checkbox"
                checked={allSelected}
                aria-label={t("bulk.selectAll")}
                onChange={(event) =>
                  setSelected(
                    event.target.checked
                      ? new Set(items.map((item) => item.item_id))
                      : new Set(),
                  )
                }
              />
              {t("bulk.selectAll")}
            </label>
          </div>
        ) : null}

        {selected.size > 0 ? (
          <div className="bulk-bar" role="region" aria-label={t("bulk.selected", { count: selected.size })}>
            <span>{t("bulk.selected", { count: selected.size })}</span>
            <Button
              variant="ghost"
              onClick={() => void setPrimary()}
              disabled={!singleSelected || busy}
            >
              {t("bulk.primary")}
            </Button>
            <Button variant="danger" onClick={() => setConfirmRemove(true)} disabled={busy}>
              {t("bulk.remove")}
            </Button>
            <Button variant="ghost" onClick={() => setSelected(new Set())}>
              {t("bulk.clear")}
            </Button>
          </div>
        ) : null}

        <div className="list">
          {items.map((item) => (
            <div
              key={`${item.item_kind}-${item.item_id}`}
              className="list-item org-item"
            >
              <input
                type="checkbox"
                checked={selected.has(item.item_id)}
                aria-label={t("bulk.selectItem", { title: item.title })}
                onChange={() => toggle(item.item_id)}
              />
              <button
                type="button"
                className="org-item-main"
                onClick={() => void openDetail(item.item_kind, item.item_id)}
              >
                <span className="memory-row-meta">
                  <Badge tone={item.item_kind === "memory" ? "info" : "neutral"}>
                    {item.item_kind === "memory"
                      ? t("common.memory")
                      : t("common.document")}
                  </Badge>
                  {item.is_primary ? (
                    <Badge tone="good">{t("org.primaryBadge")}</Badge>
                  ) : null}
                  {item.archived ? (
                    <Badge tone="warn">{t("common.archived")}</Badge>
                  ) : null}
                  <span className="muted small">{date(item.updated_at)}</span>
                </span>
                <span className="memory-row-content">{item.title}</span>
              </button>
            </div>
          ))}
        </div>

        <Pagination
          offset={offset}
          limit={PAGE_SIZE}
          count={items.length}
          hasMore={offset + items.length < (data?.total ?? 0)}
          onPrev={() => setOffset(Math.max(0, offset - PAGE_SIZE))}
          onNext={() => setOffset(offset + PAGE_SIZE)}
          disabled={loading}
        />
      </Card>

      <SidePanel
        open={detailId !== null}
        title={t("org.itemDetail")}
        subtitle={detailId ? shortId(detailId) : undefined}
        onClose={() => {
          setDetailId(null);
          setDetail(null);
        }}
      >
        {detailLoading ? <Loading /> : null}
        {detailError ? <ErrorBanner message={detailError} /> : null}
        {detail?.kind === "memory" ? (
          <div className="detail-stack">
            <div className="badge-row">
              <Badge tone="info">{t(`memoryKind.${detail.detail.memory.kind}`)}</Badge>
              <Badge>{t(`verification.${detail.detail.memory.verification}`)}</Badge>
              {detail.detail.memory.archived_at ? (
                <Badge tone="warn">{t("common.archived")}</Badge>
              ) : null}
            </div>
            <div className="detail-lead">{detail.detail.memory.content}</div>
            {detail.detail.memory.tags.length > 0 ? (
              <TagList tags={detail.detail.memory.tags} />
            ) : null}
            <dl className="kv">
              <dt>{t("common.created")}</dt>
              <dd>{date(detail.detail.memory.created_at)}</dd>
              <dt>{t("common.updated")}</dt>
              <dd>{date(detail.detail.memory.updated_at)}</dd>
              <dt>{t("common.revision")}</dt>
              <dd>{detail.detail.memory.revision}</dd>
              <dt>{t("common.sources")}</dt>
              <dd>{detail.detail.sources.length}</dd>
            </dl>
          </div>
        ) : null}
        {detail?.kind === "document" ? (
          <div className="detail-stack">
            <h3>{detail.document.title}</h3>
            <dl className="kv">
              <dt>{t("common.mediaType")}</dt>
              <dd>{detail.document.media_type}</dd>
              <dt>{t("common.updated")}</dt>
              <dd>{date(detail.document.updated_at)}</dd>
            </dl>
            <pre className="document-content">{detail.document.content}</pre>
          </div>
        ) : null}
      </SidePanel>

      <Dialog
        open={addOpen}
        title={t("org.addTitle")}
        description={t("org.addHint")}
        onClose={() => setAddOpen(false)}
        busy={busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setAddOpen(false)} disabled={busy}>
              {t("common.cancel")}
            </Button>
            <Button onClick={() => void addCandidate()} disabled={busy || !candidateId}>
              {t("org.add")}
            </Button>
          </>
        }
      >
        <div className="form-stack">
          {candidatesError ? <ErrorBanner message={candidatesError} /> : null}
          {candidates.length === 0 && !candidatesError ? (
            <EmptyState title={t("memories.emptyTitle")} />
          ) : null}
          <Field label={t("org.pickMemory")}>
            <select
              value={candidateId}
              onChange={(event) => setCandidateId(event.target.value)}
            >
              {candidates.map((candidate) => (
                <option key={candidate.id} value={candidate.id}>
                  {candidate.content.slice(0, 90)}
                </option>
              ))}
            </select>
          </Field>
          <label className="check">
            <input
              type="checkbox"
              checked={makePrimary}
              onChange={(event) => setMakePrimary(event.target.checked)}
            />
            {t("org.makePrimary")}
          </label>
        </div>
      </Dialog>

      <ConfirmDialog
        open={confirmRemove}
        title={t("org.removeTitle")}
        description={t("org.removeDescription", { count: selected.size })}
        confirmLabel={t("bulk.remove")}
        busy={busy}
        onCancel={() => setConfirmRemove(false)}
        onConfirm={() => void removeSelected()}
      />
    </>
  );
}

// --------------------------------------------------------------------- page

export default function KnowledgeSpaces() {
  const { t } = useI18n();
  const organization = useOrganizationData();
  const [selection, setSelection] = useState<OrganizationSelection>({
    spaceId: null,
    collectionId: null,
  });

  const selectedSpace =
    organization.spaces.find((space) => space.id === selection.spaceId) ?? null;
  const selectedCollection =
    organization.collections.find(
      (collection) => collection.id === selection.collectionId,
    ) ?? null;

  return (
    <div className="split-wide org-layout">
      <div className="stack">
        <OrganizationTree
          spaces={organization.spaces}
          collections={organization.collections}
          loading={organization.loading}
          error={organization.error}
          reload={() => void organization.reload()}
          selection={selection}
          onSelect={setSelection}
        />
        <TagManager />
      </div>

      <div className="stack">
        {selectedCollection ? (
          <CollectionContents collection={selectedCollection} />
        ) : (
          <Card title={selectedSpace?.name ?? t("org.title")}>
            <p className="muted">
              {selectedSpace?.description ?? t("org.spaceHint")}
            </p>
            <dl className="kv">
              <dt>{t("org.collections")}</dt>
              <dd>
                {
                  organization.collections.filter(
                    (collection) => collection.space_id === selection.spaceId,
                  ).length
                }
              </dd>
              <dt>{t("org.items")}</dt>
              <dd>
                {organization.collections
                  .filter((collection) => collection.space_id === selection.spaceId)
                  .reduce((sum, collection) => sum + collection.item_count, 0)}
              </dd>
            </dl>
            <EmptyState
              title={t("org.selectCollectionTitle")}
              description={t("org.selectCollectionHint")}
            />
          </Card>
        )}
      </div>
    </div>
  );
}

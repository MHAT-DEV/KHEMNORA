import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { api } from "../api";
import { mutations } from "../mutations";
import { useEventVersion } from "../events";
import type { Document } from "../types";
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
import { DetailList, DetailRow } from "../components/DetailRow";
import { Dialog } from "../components/Dialog";
import { shortId } from "../components/format";
import { JsonBlock } from "../components/JsonBlock";
import { Pagination } from "../components/Pagination";
import { useToast } from "../components/Toast";
import { useI18n } from "../i18n";
import { useUnsavedChanges } from "../window";

const PAGE_SIZE = 20;

export default function KnowledgeBrowser() {
  const { t, date } = useI18n();
  const toast = useToast();
  const version = useEventVersion({
    resources: ["vault", "document", "memory", "index"],
  });
  const [documents, setDocuments] = useState<Document[]>([]);
  const [offset, setOffset] = useState(0);
  const [reloadToken, setReloadToken] = useState(0);
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<Document | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const detailRequest = useRef(0);

  const [showForm, setShowForm] = useState(false);
  const [title, setTitle] = useState("");
  const [content, setContent] = useState("");
  const [origin, setOrigin] = useState("");
  const [adding, setAdding] = useState(false);
  useUnsavedChanges(
    showForm && (title.trim().length > 0 || content.trim().length > 0),
    t("knowledge.formTitle"),
    persistDocument,
  );

  const loadDocuments = useCallback(async () => {
    setListLoading(true);
    setListError(null);
    try {
      setDocuments(await api.listDocuments(PAGE_SIZE, offset));
    } catch (error) {
      setDocuments([]);
      setListError(String(error));
    } finally {
      setListLoading(false);
    }
  }, [offset]);

  useEffect(() => {
    void loadDocuments();
  }, [loadDocuments, reloadToken, version]);

  const openDocument = useCallback(async (id: string) => {
    const request = detailRequest.current + 1;
    detailRequest.current = request;
    setSelectedId(id);
    setDetail(null);
    setDetailError(null);
    setDetailLoading(true);
    try {
      const result = await api.getDocument(id);
      if (detailRequest.current === request) {
        if (result) {
          setDetail(result);
        } else {
          setDetailError(t("knowledge.detail.notFoundError"));
        }
      }
    } catch (error) {
      if (detailRequest.current === request) setDetailError(String(error));
    } finally {
      if (detailRequest.current === request) setDetailLoading(false);
    }
  }, [t]);

  /** Shared by the form and the restart guard: persists the open form. */
  async function persistDocument(): Promise<void> {
    if (!title.trim() || !content.trim()) {
      throw new Error(t("knowledge.validation.titleAndContentRequired"));
    }
    const created = await mutations.addDocument(
      title.trim(),
      content,
      origin.trim() || null,
    );
    setTitle("");
    setContent("");
    setOrigin("");
    setShowForm(false);
    setOffset(0);
    setReloadToken((token) => token + 1);
    toast.notify({
      tone: "success",
      message: t("knowledge.documentAdded", { id: shortId(created.id) }),
    });
    await openDocument(created.id);
  }

  async function handleAdd(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!title.trim() || !content.trim()) {
      toast.notify({
        tone: "warning",
        message: t("knowledge.validation.titleAndContentRequired"),
      });
      return;
    }
    setAdding(true);
    try {
      await persistDocument();
    } catch (error) {
      // The dialog stays open with the entered values.
      toast.notify({ tone: "error", message: String(error) });
    } finally {
      setAdding(false);
    }
  }

  return (
    <>
      <PageHeader
        title={t("knowledge.title")}
        subtitle={t("knowledge.subtitle")}
        actions={
          <Button
            variant={showForm ? "ghost" : "primary"}
            onClick={() => setShowForm((value) => !value)}
          >
            {showForm ? t("knowledge.closeForm") : t("knowledge.addDocument")}
          </Button>
        }
      />

      <Dialog
        open={showForm}
        title={t("knowledge.formTitle")}
        description={t("knowledge.formDescription")}
        onClose={() => setShowForm(false)}
        busy={adding}
        size="large"
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setShowForm(false)}
              disabled={adding}
            >
              {t("common.cancel")}
            </Button>
            <button
              type="submit"
              form="document-create-form"
              className="button button-primary"
              disabled={adding}
            >
              {adding ? t("knowledge.adding") : t("knowledge.addDocument")}
            </button>
          </>
        }
      >
        <form id="document-create-form" className="form-stack" onSubmit={handleAdd}>
          <Field label={t("knowledge.field.title")}>
            <input
              required
              autoFocus
              value={title}
              onChange={(event) => setTitle(event.target.value)}
            />
          </Field>
          <Field
            label={t("knowledge.field.content")}
            hint={t("knowledge.field.contentHint")}
          >
            <textarea
              required
              className="textarea-tall"
              value={content}
              onChange={(event) => setContent(event.target.value)}
            />
          </Field>
          <Field
            label={t("knowledge.field.origin")}
            hint={t("knowledge.field.originHint")}
          >
            <input
              value={origin}
              placeholder={t("knowledge.field.originPlaceholder")}
              onChange={(event) => setOrigin(event.target.value)}
            />
          </Field>
        </form>
      </Dialog>

      <div className="split knowledge-split">
        <Card title={t("knowledge.documents")} actions={<Badge>{listLoading ? "…" : documents.length}</Badge>}>
          {listError ? <ErrorBanner message={listError} /> : null}
          {listLoading ? (
            <Loading label={t("knowledge.documents.loading")} />
          ) : documents.length === 0 ? (
            <EmptyState
              title={t("knowledge.documents.emptyTitle")}
              description={t("knowledge.documents.emptyDescription")}
            />
          ) : (
            <div className="list">
              {documents.map((document) => (
                <button
                  key={document.id}
                  type="button"
                  className={`doc-row${selectedId === document.id ? " active" : ""}`}
                  onClick={() => void openDocument(document.id)}
                >
                  <span className="doc-row-title">{document.title}</span>
                  <span className="muted small">
                    {document.origin ?? t("knowledge.documents.localOrigin")} ·{" "}
                  {date(document.created_at)}
                  </span>
                </button>
              ))}
            </div>
          )}
          <Pagination
            offset={offset}
            limit={PAGE_SIZE}
            count={documents.length}
            hasMore={documents.length === PAGE_SIZE}
            onPrev={() => setOffset(Math.max(0, offset - PAGE_SIZE))}
            onNext={() => setOffset(offset + PAGE_SIZE)}
            disabled={listLoading}
          />
        </Card>

        <Card
          title={t("knowledge.detail")}
          actions={detail ? <Badge tone="info">{detail.media_type}</Badge> : undefined}
        >
          {!selectedId ? (
            <EmptyState
              title={t("knowledge.detail.emptyTitle")}
              description={t("knowledge.detail.emptyDescription")}
            />
          ) : detailLoading ? (
            <Loading label={t("knowledge.detail.loading")} />
          ) : detailError ? (
            <ErrorBanner message={detailError} />
          ) : detail ? (
            <div className="detail-stack">
              <h2 className="document-title">{detail.title}</h2>
              <DetailList>
                <DetailRow label={t("common.id")}>
                  <span className="mono">{detail.id}</span>
                </DetailRow>
                <DetailRow label={t("common.mediaType")}>{detail.media_type}</DetailRow>
                <DetailRow label={t("common.origin")}>{detail.origin ?? t("common.notAvailable")}</DetailRow>
                <DetailRow label={t("common.created")}>{date(detail.created_at)}</DetailRow>
                <DetailRow label={t("common.updated")}>{date(detail.updated_at)}</DetailRow>
                <DetailRow label={t("common.hash")}>
                  <span className="mono">{shortId(detail.content_hash)}</span>
                </DetailRow>
              </DetailList>
              <div>
                <h3 className="section-title">{t("common.metadata")}</h3>
                <JsonBlock value={detail.metadata} />
              </div>
              <div>
                <h3 className="section-title">{t("common.content")}</h3>
                <pre className="document-content">{detail.content}</pre>
              </div>
            </div>
          ) : (
            <EmptyState title={t("knowledge.detail.notFound")} />
          )}
        </Card>
      </div>
    </>
  );
}

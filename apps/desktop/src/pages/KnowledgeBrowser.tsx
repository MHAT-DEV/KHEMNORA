import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { api } from "../api";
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
import { formatDate, shortId } from "../components/format";
import { JsonBlock } from "../components/JsonBlock";
import { Notice } from "../components/Notice";
import { Pagination } from "../components/Pagination";

const PAGE_SIZE = 20;

type Feedback = { tone: "good" | "bad"; message: string };

export default function KnowledgeBrowser() {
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
  const [feedback, setFeedback] = useState<Feedback | null>(null);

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
  }, [loadDocuments, reloadToken]);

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
          setDetailError("Document not found.");
        }
      }
    } catch (error) {
      if (detailRequest.current === request) setDetailError(String(error));
    } finally {
      if (detailRequest.current === request) setDetailLoading(false);
    }
  }, []);

  async function handleAdd(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!title.trim() || !content.trim()) {
      setFeedback({ tone: "bad", message: "Title and content are required." });
      return;
    }
    setAdding(true);
    setFeedback(null);
    try {
      const created = await api.addDocument(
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
      setFeedback({ tone: "good", message: `Document ${shortId(created.id)} added.` });
      await openDocument(created.id);
    } catch (error) {
      setFeedback({ tone: "bad", message: String(error) });
    } finally {
      setAdding(false);
    }
  }

  return (
    <>
      <PageHeader
        title="Knowledge"
        subtitle="Source documents and their linked memories."
        actions={
          <Button
            variant={showForm ? "ghost" : "primary"}
            onClick={() => setShowForm((value) => !value)}
          >
            {showForm ? "Close form" : "Add document"}
          </Button>
        }
      />

      {feedback ? <Notice tone={feedback.tone}>{feedback.message}</Notice> : null}

      {showForm ? (
        <Card title="Add document">
          <form className="form-grid" onSubmit={handleAdd}>
            <Field label="Title">
              <input
                required
                value={title}
                onChange={(event) => setTitle(event.target.value)}
              />
            </Field>
            <Field label="Content" hint="UTF-8 text; Thai and other scripts are stored verbatim.">
              <textarea
                required
                className="textarea-tall"
                value={content}
                onChange={(event) => setContent(event.target.value)}
              />
            </Field>
            <Field label="Origin" hint="Optional path, URL or system that produced the document.">
              <input
                value={origin}
                placeholder="e.g. notes/architecture.md"
                onChange={(event) => setOrigin(event.target.value)}
              />
            </Field>
            <div className="row-actions">
              <Button type="submit" disabled={adding}>
                {adding ? "Adding…" : "Add document"}
              </Button>
              <Button variant="ghost" onClick={() => setShowForm(false)} disabled={adding}>
                Cancel
              </Button>
            </div>
          </form>
        </Card>
      ) : null}

      <div className="split knowledge-split">
        <Card title="Documents" actions={<Badge>{listLoading ? "…" : documents.length}</Badge>}>
          {listError ? <ErrorBanner message={listError} /> : null}
          {listLoading ? (
            <Loading label="Loading documents…" />
          ) : documents.length === 0 ? (
            <EmptyState
              title="No documents yet"
              description="Add a document to start building the knowledge base."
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
                    {document.origin ?? "local"} · {formatDate(document.created_at)}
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
          title="Document detail"
          actions={detail ? <Badge tone="info">{detail.media_type}</Badge> : undefined}
        >
          {!selectedId ? (
            <EmptyState
              title="No document selected"
              description="Pick a document to read its full content and metadata."
            />
          ) : detailLoading ? (
            <Loading label="Loading document…" />
          ) : detailError ? (
            <ErrorBanner message={detailError} />
          ) : detail ? (
            <div className="detail-stack">
              <h2 className="document-title">{detail.title}</h2>
              <DetailList>
                <DetailRow label="ID">
                  <span className="mono">{detail.id}</span>
                </DetailRow>
                <DetailRow label="Media type">{detail.media_type}</DetailRow>
                <DetailRow label="Origin">{detail.origin ?? "—"}</DetailRow>
                <DetailRow label="Created">{formatDate(detail.created_at)}</DetailRow>
                <DetailRow label="Updated">{formatDate(detail.updated_at)}</DetailRow>
                <DetailRow label="Hash">
                  <span className="mono">{shortId(detail.content_hash)}</span>
                </DetailRow>
              </DetailList>
              <div>
                <h3 className="section-title">Metadata</h3>
                <JsonBlock value={detail.metadata} />
              </div>
              <div>
                <h3 className="section-title">Content</h3>
                <pre className="document-content">{detail.content}</pre>
              </div>
            </div>
          ) : (
            <EmptyState title="Document not found" />
          )}
        </Card>
      </div>
    </>
  );
}

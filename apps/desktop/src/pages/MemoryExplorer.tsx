import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { api } from "../api";
import type {
  Memory,
  MemoryDetail,
  MemoryKind,
  MemoryPatchArgs,
  NewMemoryArgs,
  VerificationStatus,
} from "../types";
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
import { ConfirmButton } from "../components/ConfirmButton";
import { DetailList, DetailRow } from "../components/DetailRow";
import { formatDate, parseScore, shortId } from "../components/format";
import { JsonBlock } from "../components/JsonBlock";
import { Notice } from "../components/Notice";
import { Pagination } from "../components/Pagination";
import { ScoreBar } from "../components/ScoreBar";
import { TagInput, TagList } from "../components/TagInput";
import { kindTone, verificationTone } from "../components/tone";

const PAGE_SIZE = 20;

const KINDS: MemoryKind[] = [
  "episodic",
  "semantic",
  "procedural",
  "working",
  "project",
  "strategic",
];

const VERIFICATIONS: VerificationStatus[] = [
  "unverified",
  "verified",
  "user_provided",
  "ai_generated",
  "inference",
  "conflicting",
  "outdated",
];

interface CreateDraft {
  kind: MemoryKind;
  content: string;
  abstraction: string;
  tags: string[];
  cueAnchors: string[];
  confidence: string;
  verification: VerificationStatus;
  importance: string;
}

interface EditDraft {
  content: string;
  abstraction: string;
  tags: string[];
  cueAnchors: string[];
  confidence: string;
  verification: VerificationStatus;
  importance: string;
  note: string;
}

const EMPTY_CREATE: CreateDraft = {
  kind: "semantic",
  content: "",
  abstraction: "",
  tags: [],
  cueAnchors: [],
  confidence: "0.7",
  verification: "unverified",
  importance: "0.5",
};

type Feedback = { tone: "good" | "bad"; message: string };
type Busy = "create" | "update" | "archive" | "restore" | null;

export default function MemoryExplorer() {
  const [kind, setKind] = useState<MemoryKind | "">("");
  const [verification, setVerification] = useState<VerificationStatus | "">("");
  const [tagInput, setTagInput] = useState("");
  const [tag, setTag] = useState("");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [offset, setOffset] = useState(0);
  const [reloadToken, setReloadToken] = useState(0);

  const [memories, setMemories] = useState<Memory[]>([]);
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);
  const listRequest = useRef(0);

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<MemoryDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const detailRequest = useRef(0);

  const [feedback, setFeedback] = useState<Feedback | null>(null);
  const [busy, setBusy] = useState<Busy>(null);
  const [showCreate, setShowCreate] = useState(false);
  const [createDraft, setCreateDraft] = useState<CreateDraft>(EMPTY_CREATE);
  const [editDraft, setEditDraft] = useState<EditDraft | null>(null);

  // Debounce the tag filter so typing does not hammer the backend.
  useEffect(() => {
    const timer = setTimeout(() => {
      setTag(tagInput.trim());
      setOffset(0);
    }, 300);
    return () => clearTimeout(timer);
  }, [tagInput]);

  const loadMemories = useCallback(async () => {
    const request = listRequest.current + 1;
    listRequest.current = request;
    setListLoading(true);
    setListError(null);
    try {
      const result = await api.listMemories({
        kind: kind || null,
        verification: verification || null,
        tag: tag || null,
        includeArchived,
        limit: PAGE_SIZE,
        offset,
      });
      if (listRequest.current === request) setMemories(result);
    } catch (error) {
      if (listRequest.current === request) {
        setMemories([]);
        setListError(String(error));
      }
    } finally {
      if (listRequest.current === request) setListLoading(false);
    }
  }, [kind, verification, tag, includeArchived, offset]);

  useEffect(() => {
    void loadMemories();
  }, [loadMemories, reloadToken]);

  const openMemory = useCallback(async (id: string) => {
    const request = detailRequest.current + 1;
    detailRequest.current = request;
    setSelectedId(id);
    setDetail(null);
    setDetailError(null);
    setDetailLoading(true);
    try {
      const result = await api.getMemory(id);
      if (detailRequest.current === request) setDetail(result);
    } catch (error) {
      if (detailRequest.current === request) setDetailError(String(error));
    } finally {
      if (detailRequest.current === request) setDetailLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!detail) {
      setEditDraft(null);
      return;
    }
    const memory = detail.memory;
    setEditDraft({
      content: memory.content,
      abstraction: memory.abstraction ?? "",
      tags: memory.tags,
      cueAnchors: memory.cue_anchors,
      confidence: String(memory.confidence),
      verification: memory.verification,
      importance: String(memory.importance),
      note: "",
    });
  }, [detail]);

  async function handleCreate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!createDraft.content.trim()) {
      setFeedback({ tone: "bad", message: "Memory content is required." });
      return;
    }
    setBusy("create");
    setFeedback(null);
    const input: NewMemoryArgs = {
      kind: createDraft.kind,
      content: createDraft.content.trim(),
      abstraction: createDraft.abstraction.trim() || null,
      tags: createDraft.tags,
      cueAnchors: createDraft.cueAnchors,
      confidence: parseScore(createDraft.confidence, 0.7),
      verification: createDraft.verification,
      importance: parseScore(createDraft.importance, 0.5),
    };
    try {
      const created = await api.createMemory(input);
      setFeedback({ tone: "good", message: `Memory ${shortId(created.id)} created.` });
      setCreateDraft(EMPTY_CREATE);
      setShowCreate(false);
      setOffset(0);
      setReloadToken((token) => token + 1);
      await openMemory(created.id);
    } catch (error) {
      setFeedback({ tone: "bad", message: String(error) });
    } finally {
      setBusy(null);
    }
  }

  async function handleUpdate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!selectedId || !editDraft) return;
    if (!editDraft.content.trim()) {
      setFeedback({ tone: "bad", message: "Memory content is required." });
      return;
    }
    setBusy("update");
    setFeedback(null);
    const patch: MemoryPatchArgs = {
      content: editDraft.content.trim(),
      abstraction: editDraft.abstraction.trim() || null,
      tags: editDraft.tags,
      cueAnchors: editDraft.cueAnchors,
      confidence: parseScore(editDraft.confidence, 0.7),
      verification: editDraft.verification,
      importance: parseScore(editDraft.importance, 0.5),
      archive: false,
      restore: false,
      note: editDraft.note.trim() || null,
    };
    try {
      await api.updateMemory(selectedId, patch);
      setFeedback({ tone: "good", message: "Memory updated." });
      setReloadToken((token) => token + 1);
      await openMemory(selectedId);
    } catch (error) {
      setFeedback({ tone: "bad", message: String(error) });
    } finally {
      setBusy(null);
    }
  }

  async function archiveSelected() {
    if (!selectedId) return;
    setBusy("archive");
    setFeedback(null);
    try {
      await api.archiveMemory(selectedId);
      setFeedback({ tone: "good", message: "Memory archived." });
      setReloadToken((token) => token + 1);
      await openMemory(selectedId);
    } catch (error) {
      setFeedback({ tone: "bad", message: String(error) });
    } finally {
      setBusy(null);
    }
  }

  async function restoreSelected() {
    if (!selectedId) return;
    setBusy("restore");
    setFeedback(null);
    try {
      await api.updateMemory(selectedId, {
        archive: false,
        restore: true,
        note: "Restored from Memory Explorer",
      });
      setFeedback({ tone: "good", message: "Memory restored." });
      setReloadToken((token) => token + 1);
      await openMemory(selectedId);
    } catch (error) {
      setFeedback({ tone: "bad", message: String(error) });
    } finally {
      setBusy(null);
    }
  }

  const memory = detail?.memory;

  return (
    <>
      <PageHeader
        title="Memory Explorer"
        subtitle="Browse, inspect and edit memory records."
        actions={
          <Button
            variant={showCreate ? "ghost" : "primary"}
            onClick={() => setShowCreate((value) => !value)}
          >
            {showCreate ? "Close form" : "New memory"}
          </Button>
        }
      />

      {feedback ? <Notice tone={feedback.tone}>{feedback.message}</Notice> : null}

      {showCreate ? (
        <Card title="New memory">
          <form className="form-grid" onSubmit={handleCreate}>
            <div className="form-row">
              <Field label="Kind">
                <select
                  value={createDraft.kind}
                  onChange={(event) =>
                    setCreateDraft({ ...createDraft, kind: event.target.value as MemoryKind })
                  }
                >
                  {KINDS.map((item) => (
                    <option key={item} value={item}>
                      {item}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="Verification">
                <select
                  value={createDraft.verification}
                  onChange={(event) =>
                    setCreateDraft({
                      ...createDraft,
                      verification: event.target.value as VerificationStatus,
                    })
                  }
                >
                  {VERIFICATIONS.map((item) => (
                    <option key={item} value={item}>
                      {item}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="Confidence">
                <input
                  type="number"
                  min={0}
                  max={1}
                  step={0.05}
                  value={createDraft.confidence}
                  onChange={(event) =>
                    setCreateDraft({ ...createDraft, confidence: event.target.value })
                  }
                />
              </Field>
              <Field label="Importance">
                <input
                  type="number"
                  min={0}
                  max={1}
                  step={0.05}
                  value={createDraft.importance}
                  onChange={(event) =>
                    setCreateDraft({ ...createDraft, importance: event.target.value })
                  }
                />
              </Field>
            </div>
            <Field label="Content">
              <textarea
                required
                value={createDraft.content}
                onChange={(event) =>
                  setCreateDraft({ ...createDraft, content: event.target.value })
                }
              />
            </Field>
            <Field label="Abstraction" hint="Optional one-line summary.">
              <input
                value={createDraft.abstraction}
                onChange={(event) =>
                  setCreateDraft({ ...createDraft, abstraction: event.target.value })
                }
              />
            </Field>
            <Field label="Tags">
              <TagInput
                value={createDraft.tags}
                onChange={(tags) => setCreateDraft({ ...createDraft, tags })}
              />
            </Field>
            <Field label="Cue anchors">
              <TagInput
                value={createDraft.cueAnchors}
                onChange={(cueAnchors) => setCreateDraft({ ...createDraft, cueAnchors })}
              />
            </Field>
            <div className="row-actions">
              <Button type="submit" disabled={busy !== null}>
                {busy === "create" ? "Creating…" : "Create memory"}
              </Button>
              <Button
                variant="ghost"
                onClick={() => setShowCreate(false)}
                disabled={busy !== null}
              >
                Cancel
              </Button>
            </div>
          </form>
        </Card>
      ) : null}

      <div className="split memory-split">
        <Card
          title="Memories"
          actions={<Badge>{listLoading ? "…" : memories.length}</Badge>}
        >
          <div className="toolbar">
            <Field label="Kind">
              <select
                value={kind}
                onChange={(event) => {
                  setKind(event.target.value as MemoryKind | "");
                  setOffset(0);
                }}
              >
                <option value="">All kinds</option>
                {KINDS.map((item) => (
                  <option key={item} value={item}>
                    {item}
                  </option>
                ))}
              </select>
            </Field>
            <Field label="Verification">
              <select
                value={verification}
                onChange={(event) => {
                  setVerification(event.target.value as VerificationStatus | "");
                  setOffset(0);
                }}
              >
                <option value="">Any status</option>
                {VERIFICATIONS.map((item) => (
                  <option key={item} value={item}>
                    {item}
                  </option>
                ))}
              </select>
            </Field>
            <Field label="Tag">
              <input
                value={tagInput}
                placeholder="e.g. sqlite"
                onChange={(event) => setTagInput(event.target.value)}
              />
            </Field>
            <label className="check">
              <input
                type="checkbox"
                checked={includeArchived}
                onChange={(event) => {
                  setIncludeArchived(event.target.checked);
                  setOffset(0);
                }}
              />
              Include archived
            </label>
          </div>

          {listError ? <ErrorBanner message={listError} /> : null}

          {listLoading ? (
            <Loading label="Loading memories…" />
          ) : memories.length === 0 ? (
            <EmptyState
              title="No memories match"
              description="Adjust the filters or create a new memory."
            />
          ) : (
            <div className="list">
              {memories.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className={`memory-row${selectedId === item.id ? " active" : ""}`}
                  onClick={() => void openMemory(item.id)}
                >
                  <span className="memory-row-head">
                    <Badge tone={kindTone(item.kind)}>{item.kind}</Badge>
                    <Badge tone={verificationTone(item.verification)}>
                      {item.verification}
                    </Badge>
                    {item.archived_at ? <Badge tone="warn">archived</Badge> : null}
                    <span className="muted memory-row-date">{formatDate(item.updated_at)}</span>
                  </span>
                  <span className="memory-row-content">{item.content}</span>
                  {item.tags.length > 0 ? <TagList tags={item.tags} /> : null}
                </button>
              ))}
            </div>
          )}

          <Pagination
            offset={offset}
            limit={PAGE_SIZE}
            count={memories.length}
            hasMore={memories.length === PAGE_SIZE}
            onPrev={() => setOffset(Math.max(0, offset - PAGE_SIZE))}
            onNext={() => setOffset(offset + PAGE_SIZE)}
            disabled={listLoading}
          />
        </Card>

        <Card
          title="Memory detail"
          actions={memory ? <Badge>revision {memory.revision}</Badge> : undefined}
        >
          {!selectedId ? (
            <EmptyState
              title="No memory selected"
              description="Pick a memory from the list to inspect metadata, sources and revisions."
            />
          ) : detailLoading ? (
            <Loading label="Loading memory…" />
          ) : detailError ? (
            <ErrorBanner message={detailError} />
          ) : detail && memory ? (
            <div className="detail-stack">
              <div className="detail-head">
                <div className="badge-row">
                  <Badge tone={kindTone(memory.kind)}>{memory.kind}</Badge>
                  <Badge tone={verificationTone(memory.verification)}>
                    {memory.verification}
                  </Badge>
                  {memory.archived_at ? <Badge tone="warn">archived</Badge> : null}
                </div>
                <div className="row-actions">
                  {memory.archived_at ? (
                    <Button
                      variant="ghost"
                      onClick={() => void restoreSelected()}
                      disabled={busy !== null}
                    >
                      {busy === "restore" ? "Restoring…" : "Restore"}
                    </Button>
                  ) : (
                    <ConfirmButton
                      confirmLabel="Archive memory"
                      onConfirm={() => void archiveSelected()}
                      disabled={busy !== null}
                    >
                      Archive
                    </ConfirmButton>
                  )}
                </div>
              </div>

              <div className="memory-content">{memory.content}</div>
              {memory.abstraction ? <p className="muted">{memory.abstraction}</p> : null}

              <div className="score-row">
                <ScoreBar label="Confidence" value={memory.confidence} />
                <ScoreBar label="Importance" value={memory.importance} />
              </div>

              <DetailList>
                <DetailRow label="ID">
                  <span className="mono">{memory.id}</span>
                </DetailRow>
                <DetailRow label="Kind">{memory.kind}</DetailRow>
                <DetailRow label="Verification">{memory.verification}</DetailRow>
                <DetailRow label="Created">{formatDate(memory.created_at)}</DetailRow>
                <DetailRow label="Updated">{formatDate(memory.updated_at)}</DetailRow>
                <DetailRow label="Valid from">{formatDate(memory.valid_from)}</DetailRow>
                <DetailRow label="Valid to">{formatDate(memory.valid_to)}</DetailRow>
                <DetailRow label="Archived">{formatDate(memory.archived_at)}</DetailRow>
                <DetailRow label="Revision">{memory.revision}</DetailRow>
              </DetailList>

              <div>
                <h3 className="section-title">Tags</h3>
                {memory.tags.length > 0 ? (
                  <TagList tags={memory.tags} />
                ) : (
                  <p className="muted">No tags.</p>
                )}
              </div>

              <div>
                <h3 className="section-title">Cue anchors</h3>
                {memory.cue_anchors.length > 0 ? (
                  <TagList tags={memory.cue_anchors} />
                ) : (
                  <p className="muted">No cue anchors.</p>
                )}
              </div>

              <div>
                <h3 className="section-title">Metadata</h3>
                <JsonBlock value={memory.metadata} />
              </div>

              <div>
                <h3 className="section-title">Sources</h3>
                {detail.sources.length === 0 ? (
                  <p className="muted">No sources linked.</p>
                ) : (
                  <div className="list">
                    {detail.sources.map((source) => (
                      <div className="list-item" key={source.id}>
                        <div className="muted mono">
                          {source.document_id ? shortId(source.document_id) : "no document"}
                          {source.locator ? ` · ${source.locator}` : ""}
                        </div>
                        {source.quote ? (
                          <blockquote className="quote">{source.quote}</blockquote>
                        ) : null}
                        <div className="muted small">{formatDate(source.created_at)}</div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div>
                <h3 className="section-title">Revision history</h3>
                {detail.revisions.length === 0 ? (
                  <p className="muted">No revisions.</p>
                ) : (
                  <div className="list">
                    {detail.revisions.map((revision) => (
                      <details
                        className="list-item"
                        key={`${revision.memory_id}-${revision.revision}`}
                      >
                        <summary>
                          <span className="mono">r{revision.revision}</span> ·{" "}
                          {revision.change_kind}{" "}
                          <span className="muted">· {formatDate(revision.changed_at)}</span>
                        </summary>
                        {revision.note ? <p className="muted">{revision.note}</p> : null}
                        <JsonBlock value={revision.snapshot} maxHeight={200} />
                      </details>
                    ))}
                  </div>
                )}
              </div>

              {editDraft ? (
                <details className="edit-details">
                  <summary>Edit memory</summary>
                  <div className="edit-details-body">
                  <form className="form-grid" onSubmit={handleUpdate}>
                    <Field label="Content">
                      <textarea
                        value={editDraft.content}
                        onChange={(event) =>
                          setEditDraft({ ...editDraft, content: event.target.value })
                        }
                      />
                    </Field>
                    <Field label="Abstraction">
                      <input
                        value={editDraft.abstraction}
                        onChange={(event) =>
                          setEditDraft({ ...editDraft, abstraction: event.target.value })
                        }
                      />
                    </Field>
                    <div className="form-row">
                      <Field label="Confidence">
                        <input
                          type="number"
                          min={0}
                          max={1}
                          step={0.05}
                          value={editDraft.confidence}
                          onChange={(event) =>
                            setEditDraft({ ...editDraft, confidence: event.target.value })
                          }
                        />
                      </Field>
                      <Field label="Importance">
                        <input
                          type="number"
                          min={0}
                          max={1}
                          step={0.05}
                          value={editDraft.importance}
                          onChange={(event) =>
                            setEditDraft({ ...editDraft, importance: event.target.value })
                          }
                        />
                      </Field>
                      <Field label="Verification">
                        <select
                          value={editDraft.verification}
                          onChange={(event) =>
                            setEditDraft({
                              ...editDraft,
                              verification: event.target.value as VerificationStatus,
                            })
                          }
                        >
                          {VERIFICATIONS.map((item) => (
                            <option key={item} value={item}>
                              {item}
                            </option>
                          ))}
                        </select>
                      </Field>
                    </div>
                    <Field label="Tags">
                      <TagInput
                        value={editDraft.tags}
                        onChange={(tags) => setEditDraft({ ...editDraft, tags })}
                      />
                    </Field>
                    <Field label="Cue anchors">
                      <TagInput
                        value={editDraft.cueAnchors}
                        onChange={(cueAnchors) => setEditDraft({ ...editDraft, cueAnchors })}
                      />
                    </Field>
                    <Field label="Change note" hint="Recorded with the revision.">
                      <input
                        value={editDraft.note}
                        onChange={(event) =>
                          setEditDraft({ ...editDraft, note: event.target.value })
                        }
                      />
                    </Field>
                    <div className="row-actions">
                      <Button type="submit" disabled={busy !== null}>
                        {busy === "update" ? "Saving…" : "Save changes"}
                      </Button>
                    </div>
                  </form>
                  </div>
                </details>
              ) : null}
            </div>
          ) : (
            <EmptyState title="Memory not found" />
          )}
        </Card>
      </div>
    </>
  );
}

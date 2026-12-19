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
import { parseScore, shortId } from "../components/format";
import { JsonBlock } from "../components/JsonBlock";
import { Notice } from "../components/Notice";
import { Pagination } from "../components/Pagination";
import { ScoreBar } from "../components/ScoreBar";
import { TagInput, TagList } from "../components/TagInput";
import { kindTone, verificationTone } from "../components/tone";
import { useI18n } from "../i18n";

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
  const { t, date } = useI18n();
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
      setFeedback({ tone: "bad", message: t("memories.contentRequired") });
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
      setFeedback({
        tone: "good",
        message: t("memories.created", { id: shortId(created.id) }),
      });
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
      setFeedback({ tone: "bad", message: t("memories.contentRequired") });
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
      setFeedback({ tone: "good", message: t("memories.updated") });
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
      setFeedback({ tone: "good", message: t("memories.archived") });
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
        note: t("memories.restoreNote"),
      });
      setFeedback({ tone: "good", message: t("memories.restored") });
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
        title={t("memories.title")}
        subtitle={t("memories.subtitle")}
        actions={
          <Button
            variant={showCreate ? "ghost" : "primary"}
            onClick={() => setShowCreate((value) => !value)}
          >
            {showCreate ? t("memories.closeForm") : t("memories.newMemory")}
          </Button>
        }
      />

      {feedback ? <Notice tone={feedback.tone}>{feedback.message}</Notice> : null}

      {showCreate ? (
        <Card title={t("memories.newMemory")}>
          <form className="form-grid" onSubmit={handleCreate}>
            <div className="form-row">
              <Field label={t("common.kind")}>
                <select
                  value={createDraft.kind}
                  onChange={(event) =>
                    setCreateDraft({ ...createDraft, kind: event.target.value as MemoryKind })
                  }
                >
                  {KINDS.map((item) => (
                    <option key={item} value={item}>
                      {t(`memoryKind.${item}`)}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label={t("common.verification")}>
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
                      {t(`verification.${item}`)}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label={t("common.confidence")}>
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
              <Field label={t("common.importance")}>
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
            <Field label={t("common.content")}>
              <textarea
                required
                value={createDraft.content}
                onChange={(event) =>
                  setCreateDraft({ ...createDraft, content: event.target.value })
                }
              />
            </Field>
            <Field label={t("common.abstraction")} hint={t("memories.abstractionHint")}>
              <input
                value={createDraft.abstraction}
                onChange={(event) =>
                  setCreateDraft({ ...createDraft, abstraction: event.target.value })
                }
              />
            </Field>
            <Field label={t("common.tags")}>
              <TagInput
                value={createDraft.tags}
                onChange={(tags) => setCreateDraft({ ...createDraft, tags })}
              />
            </Field>
            <Field label={t("common.cueAnchors")}>
              <TagInput
                value={createDraft.cueAnchors}
                onChange={(cueAnchors) => setCreateDraft({ ...createDraft, cueAnchors })}
              />
            </Field>
            <div className="row-actions">
              <Button type="submit" disabled={busy !== null}>
                {busy === "create" ? t("common.creating") : t("memories.create")}
              </Button>
              <Button
                variant="ghost"
                onClick={() => setShowCreate(false)}
                disabled={busy !== null}
              >
                {t("common.cancel")}
              </Button>
            </div>
          </form>
        </Card>
      ) : null}

      <div className="split memory-split">
        <Card
          title={t("memories.listTitle")}
          actions={<Badge>{listLoading ? "…" : memories.length}</Badge>}
        >
          <div className="toolbar">
            <Field label={t("common.kind")}>
              <select
                value={kind}
                onChange={(event) => {
                  setKind(event.target.value as MemoryKind | "");
                  setOffset(0);
                }}
              >
                <option value="">{t("common.allKinds")}</option>
                {KINDS.map((item) => (
                  <option key={item} value={item}>
                    {t(`memoryKind.${item}`)}
                  </option>
                ))}
              </select>
            </Field>
            <Field label={t("common.verification")}>
              <select
                value={verification}
                onChange={(event) => {
                  setVerification(event.target.value as VerificationStatus | "");
                  setOffset(0);
                }}
              >
                <option value="">{t("common.anyStatus")}</option>
                {VERIFICATIONS.map((item) => (
                  <option key={item} value={item}>
                    {t(`verification.${item}`)}
                  </option>
                ))}
              </select>
            </Field>
            <Field label={t("common.tag")}>
              <input
                value={tagInput}
                placeholder={t("memories.tagPlaceholder")}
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
              {t("common.includeArchived")}
            </label>
          </div>

          {listError ? <ErrorBanner message={listError} /> : null}

          {listLoading ? (
            <Loading label={t("memories.loading")} />
          ) : memories.length === 0 ? (
            <EmptyState
              title={t("memories.emptyTitle")}
              description={t("memories.emptyDescription")}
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
                    <Badge tone={kindTone(item.kind)}>{t(`memoryKind.${item.kind}`)}</Badge>
                    <Badge tone={verificationTone(item.verification)}>
                      {t(`verification.${item.verification}`)}
                    </Badge>
                    {item.archived_at ? (
                      <Badge tone="warn">{t("common.archived")}</Badge>
                    ) : null}
                    <span className="muted memory-row-date">{date(item.updated_at)}</span>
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
          title={t("memories.detailTitle")}
          actions={
            memory ? (
              <Badge>{t("memories.revisionBadge", { revision: memory.revision })}</Badge>
            ) : undefined
          }
        >
          {!selectedId ? (
            <EmptyState
              title={t("memories.noSelectionTitle")}
              description={t("memories.noSelectionDescription")}
            />
          ) : detailLoading ? (
            <Loading label={t("memories.detailLoading")} />
          ) : detailError ? (
            <ErrorBanner message={detailError} />
          ) : detail && memory ? (
            <div className="detail-stack">
              <div className="detail-head">
                <div className="badge-row">
                  <Badge tone={kindTone(memory.kind)}>{t(`memoryKind.${memory.kind}`)}</Badge>
                  <Badge tone={verificationTone(memory.verification)}>
                    {t(`verification.${memory.verification}`)}
                  </Badge>
                  {memory.archived_at ? (
                    <Badge tone="warn">{t("common.archived")}</Badge>
                  ) : null}
                </div>
                <div className="row-actions">
                  {memory.archived_at ? (
                    <Button
                      variant="ghost"
                      onClick={() => void restoreSelected()}
                      disabled={busy !== null}
                    >
                      {busy === "restore" ? t("memories.restoring") : t("memories.restore")}
                    </Button>
                  ) : (
                    <ConfirmButton
                      confirmLabel={t("memories.archiveConfirm")}
                      onConfirm={() => void archiveSelected()}
                      disabled={busy !== null}
                    >
                      {t("memories.archive")}
                    </ConfirmButton>
                  )}
                </div>
              </div>

              <div className="memory-content">{memory.content}</div>
              {memory.abstraction ? <p className="muted">{memory.abstraction}</p> : null}

              <div className="score-row">
                <ScoreBar label={t("common.confidence")} value={memory.confidence} />
                <ScoreBar label={t("common.importance")} value={memory.importance} />
              </div>

              <DetailList>
                <DetailRow label={t("common.id")}>
                  <span className="mono">{memory.id}</span>
                </DetailRow>
                <DetailRow label={t("common.kind")}>
                  {t(`memoryKind.${memory.kind}`)}
                </DetailRow>
                <DetailRow label={t("common.verification")}>
                  {t(`verification.${memory.verification}`)}
                </DetailRow>
                <DetailRow label={t("common.created")}>{date(memory.created_at)}</DetailRow>
                <DetailRow label={t("common.updated")}>{date(memory.updated_at)}</DetailRow>
                <DetailRow label={t("memories.validFrom")}>{date(memory.valid_from)}</DetailRow>
                <DetailRow label={t("memories.validTo")}>{date(memory.valid_to)}</DetailRow>
                <DetailRow label={t("memories.archivedAt")}>{date(memory.archived_at)}</DetailRow>
                <DetailRow label={t("common.revision")}>{memory.revision}</DetailRow>
              </DetailList>

              <div>
                <h3 className="section-title">{t("common.tags")}</h3>
                {memory.tags.length > 0 ? (
                  <TagList tags={memory.tags} />
                ) : (
                  <p className="muted">{t("memories.noTags")}</p>
                )}
              </div>

              <div>
                <h3 className="section-title">{t("common.cueAnchors")}</h3>
                {memory.cue_anchors.length > 0 ? (
                  <TagList tags={memory.cue_anchors} />
                ) : (
                  <p className="muted">{t("memories.noCueAnchors")}</p>
                )}
              </div>

              <div>
                <h3 className="section-title">{t("common.metadata")}</h3>
                <JsonBlock value={memory.metadata} />
              </div>

              <div>
                <h3 className="section-title">{t("common.sources")}</h3>
                {detail.sources.length === 0 ? (
                  <p className="muted">{t("memories.noSources")}</p>
                ) : (
                  <div className="list">
                    {detail.sources.map((source) => (
                      <div className="list-item" key={source.id}>
                        <div className="muted mono">
                          {source.document_id
                            ? shortId(source.document_id)
                            : t("memories.noDocument")}
                          {source.locator ? ` · ${source.locator}` : ""}
                        </div>
                        {source.quote ? (
                          <blockquote className="quote">{source.quote}</blockquote>
                        ) : null}
                        <div className="muted small">{date(source.created_at)}</div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div>
                <h3 className="section-title">{t("memories.revisionHistory")}</h3>
                {detail.revisions.length === 0 ? (
                  <p className="muted">{t("memories.noRevisions")}</p>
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
                          <span className="muted">· {date(revision.changed_at)}</span>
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
                  <summary>{t("common.editMemory")}</summary>
                  <div className="edit-details-body">
                  <form className="form-grid" onSubmit={handleUpdate}>
                    <Field label={t("common.content")}>
                      <textarea
                        value={editDraft.content}
                        onChange={(event) =>
                          setEditDraft({ ...editDraft, content: event.target.value })
                        }
                      />
                    </Field>
                    <Field label={t("common.abstraction")}>
                      <input
                        value={editDraft.abstraction}
                        onChange={(event) =>
                          setEditDraft({ ...editDraft, abstraction: event.target.value })
                        }
                      />
                    </Field>
                    <div className="form-row">
                      <Field label={t("common.confidence")}>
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
                      <Field label={t("common.importance")}>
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
                      <Field label={t("common.verification")}>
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
                              {t(`verification.${item}`)}
                            </option>
                          ))}
                        </select>
                      </Field>
                    </div>
                    <Field label={t("common.tags")}>
                      <TagInput
                        value={editDraft.tags}
                        onChange={(tags) => setEditDraft({ ...editDraft, tags })}
                      />
                    </Field>
                    <Field label={t("common.cueAnchors")}>
                      <TagInput
                        value={editDraft.cueAnchors}
                        onChange={(cueAnchors) => setEditDraft({ ...editDraft, cueAnchors })}
                      />
                    </Field>
                    <Field label={t("common.changeNote")} hint={t("common.changeNoteHint")}>
                      <input
                        value={editDraft.note}
                        onChange={(event) =>
                          setEditDraft({ ...editDraft, note: event.target.value })
                        }
                      />
                    </Field>
                    <div className="row-actions">
                      <Button type="submit" disabled={busy !== null}>
                        {busy === "update" ? t("common.saving") : t("common.saveChanges")}
                      </Button>
                    </div>
                  </form>
                  </div>
                </details>
              ) : null}
            </div>
          ) : (
            <EmptyState title={t("memories.notFound")} />
          )}
        </Card>
      </div>
    </>
  );
}

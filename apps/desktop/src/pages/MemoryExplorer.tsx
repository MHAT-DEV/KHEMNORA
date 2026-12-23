import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { api } from "../api";
import { mutations } from "../mutations";
import { useEventVersion } from "../events";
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
import { ConfirmDialog } from "../components/ConfirmDialog";
import { ContextMenu, type ContextMenuEntry, type ContextMenuEvent } from "../components/ContextMenu";
import { DetailList, DetailRow } from "../components/DetailRow";
import { Dialog } from "../components/Dialog";
import { parseScore, shortId } from "../components/format";
import { JsonBlock } from "../components/JsonBlock";
import { MemoryAiAssist } from "../components/MemoryAiAssist";
import { MemoryCollectionSummary } from "../components/MemoryCollectionSummary";
import { RelatedKnowledgePanel } from "../components/RelatedKnowledgePanel";
import { MemoryOrganization } from "../components/MemoryOrganization";
import { Pagination } from "../components/Pagination";
import { SavedViews } from "../components/SavedViews";
import { ScoreBar } from "../components/ScoreBar";
import { SidePanel } from "../components/SidePanel";
import { TagInput, TagList } from "../components/TagInput";
import { useToast } from "../components/Toast";
import { kindTone, verificationTone } from "../components/tone";
import { useI18n } from "../i18n";
import { useUnsavedChanges } from "../window";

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

interface MemoryDraft {
  kind: MemoryKind;
  content: string;
  abstraction: string;
  tags: string[];
  cueAnchors: string[];
  confidence: string;
  verification: VerificationStatus;
  importance: string;
  note: string;
}

const EMPTY_DRAFT: MemoryDraft = {
  kind: "semantic",
  content: "",
  abstraction: "",
  tags: [],
  cueAnchors: [],
  confidence: "0.7",
  verification: "unverified",
  importance: "0.5",
  note: "",
};

type Busy = "create" | "update" | "archive" | "restore" | "delete" | null;
type PendingConfirm = "archive" | "delete" | null;

/**
 * Shared fields for capture and edit. `kind` is immutable after creation and
 * the change note only exists on edits, so each mode hides what it cannot set.
 */
function MemoryFields({
  idPrefix,
  draft,
  onChange,
  mode,
  disabled,
}: {
  idPrefix: string;
  draft: MemoryDraft;
  onChange: (draft: MemoryDraft) => void;
  mode: "create" | "edit";
  disabled: boolean;
}) {
  const { t } = useI18n();
  return (
    <div className="form-stack">
      <Field label={t("common.content")}>
        <textarea
          id={`${idPrefix}-content`}
          required
          autoFocus
          rows={5}
          value={draft.content}
          placeholder={t("memories.contentPlaceholder")}
          onChange={(event) => onChange({ ...draft, content: event.target.value })}
        />
      </Field>

      {mode === "create" ? (
        <div className="form-row">
          <Field label={t("common.kind")}>
            <select
              value={draft.kind}
              disabled={disabled}
              onChange={(event) =>
                onChange({ ...draft, kind: event.target.value as MemoryKind })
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
              value={draft.verification}
              disabled={disabled}
              onChange={(event) =>
                onChange({
                  ...draft,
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
      ) : (
        <Field label={t("common.verification")}>
          <select
            value={draft.verification}
            disabled={disabled}
            onChange={(event) =>
              onChange({
                ...draft,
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
      )}

      <details className="disclosure">
        <summary>{t("memories.moreOptions")}</summary>
        <div className="form-stack">
          <Field label={t("common.tags")}>
            <TagInput
              value={draft.tags}
              onChange={(tags) => onChange({ ...draft, tags })}
            />
          </Field>
          <Field label={t("common.cueAnchors")}>
            <TagInput
              value={draft.cueAnchors}
              onChange={(cueAnchors) => onChange({ ...draft, cueAnchors })}
            />
          </Field>
          <Field label={t("common.abstraction")}>
            <input
              value={draft.abstraction}
              disabled={disabled}
              onChange={(event) =>
                onChange({ ...draft, abstraction: event.target.value })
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
                value={draft.confidence}
                disabled={disabled}
                onChange={(event) =>
                  onChange({ ...draft, confidence: event.target.value })
                }
              />
            </Field>
            <Field label={t("common.importance")}>
              <input
                type="number"
                min={0}
                max={1}
                step={0.05}
                value={draft.importance}
                disabled={disabled}
                onChange={(event) =>
                  onChange({ ...draft, importance: event.target.value })
                }
              />
            </Field>
          </div>
          {mode === "edit" ? (
            <Field label={t("common.changeNote")} hint={t("common.changeNoteHint")}>
              <input
                value={draft.note}
                disabled={disabled}
                onChange={(event) =>
                  onChange({ ...draft, note: event.target.value })
                }
              />
            </Field>
          ) : null}
        </div>
      </details>
    </div>
  );
}

export default function MemoryExplorer({
  initialMemoryId,
  onInitialMemoryOpened,
}: {
  /** Open this memory once, for example from a quality issue. */
  initialMemoryId?: string | null;
  onInitialMemoryOpened?: () => void;
} = {}) {
  const { t, date } = useI18n();
  const toast = useToast();

  // Filters.
  const [kind, setKind] = useState<MemoryKind | "">("");
  const [verification, setVerification] = useState<VerificationStatus | "">("");
  const [tagInput, setTagInput] = useState("");
  const [tag, setTag] = useState("");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [showFilters, setShowFilters] = useState(false);
  const [offset, setOffset] = useState(0);

  // Lists and details.
  const [memories, setMemories] = useState<Memory[]>([]);
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);
  const listRequest = useRef(0);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<MemoryDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const detailRequest = useRef(0);

  // Dialogs and feedback.
  const [createOpen, setCreateOpen] = useState(false);
  const [createDraft, setCreateDraft] = useState<MemoryDraft>(EMPTY_DRAFT);
  const [editOpen, setEditOpen] = useState(false);
  const [editDraft, setEditDraft] = useState<MemoryDraft>(EMPTY_DRAFT);
  const [editBaseRevision, setEditBaseRevision] = useState(0);
  // Drafts as opened, so closing a dialog can tell a real edit from a no-op.
  const [createBaseline, setCreateBaseline] = useState<MemoryDraft>(EMPTY_DRAFT);
  const [editBaseline, setEditBaseline] = useState<MemoryDraft>(EMPTY_DRAFT);
  const [discard, setDiscard] = useState<"create" | "edit" | null>(null);
  const [hasConflict, setHasConflict] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState<Busy>(null);
  const [confirm, setConfirm] = useState<PendingConfirm>(null);
  const editState = useRef({ open: false, baseRevision: 0 });
  editState.current = { open: editOpen, baseRevision: editBaseRevision };

  // The titlebar close button, Alt+F4 and the updater restart consult this.
  useUnsavedChanges(
    createOpen && createDraft.content.trim().length > 0,
    t("memories.captureTitle"),
    persistCreate,
  );
  useUnsavedChanges(
    editOpen && editDraft.content.trim().length > 0,
    t("memories.editTitle"),
    persistUpdate,
  );

  // Live updates from this window and from other processes.
  const version = useEventVersion({
    resources: ["vault", "memory", "document", "index"],
  });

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

  // Reloads on filter changes, after local edits, and on live events.
  useEffect(() => {
    void loadMemories();
  }, [loadMemories, version]);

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

  // A quality issue can ask this page to open one memory. Consume the request
  // once so later renders do not reopen it.
  useEffect(() => {
    if (!initialMemoryId) return;
    void openMemory(initialMemoryId);
    onInitialMemoryOpened?.();
  }, [initialMemoryId, onInitialMemoryOpened, openMemory]);

  // Refresh the open detail silently after a live change. An edit in progress
  // is never overwritten: it is flagged as stale instead.
  useEffect(() => {
    if (version === 0 || !selectedId) return;
    let cancelled = false;
    api
      .getMemory(selectedId)
      .then((fresh) => {
        if (cancelled) return;
        setDetail(fresh);
        const editing = editState.current;
        if (editing.open && fresh.memory.revision !== editing.baseRevision) {
          setHasConflict(true);
        }
      })
      .catch(() => {
        // A deletion from another process is reported by the next list load.
      });
    return () => {
      cancelled = true;
    };
  }, [version, selectedId]);

  function openCreate() {
    setCreateDraft(EMPTY_DRAFT);
    setCreateBaseline(EMPTY_DRAFT);
    setFormError(null);
    setCreateOpen(true);
  }

  function openEdit() {
    if (!detail) return;
    const memory = detail.memory;
    const draft: MemoryDraft = {
      kind: memory.kind,
      content: memory.content,
      abstraction: memory.abstraction ?? "",
      tags: memory.tags,
      cueAnchors: memory.cue_anchors,
      confidence: String(memory.confidence),
      verification: memory.verification,
      importance: String(memory.importance),
      note: "",
    };
    setEditDraft(draft);
    setEditBaseline(draft);
    setEditBaseRevision(memory.revision);
    setHasConflict(false);
    setFormError(null);
    setEditOpen(true);
  }

  /** Close only when nothing was typed; otherwise ask before losing it. */
  function requestCloseCreate() {
    if (busy !== null) return;
    if (JSON.stringify(createDraft) !== JSON.stringify(createBaseline)) {
      setDiscard("create");
      return;
    }
    setCreateOpen(false);
  }

  function requestCloseEdit() {
    if (busy !== null) return;
    if (JSON.stringify(editDraft) !== JSON.stringify(editBaseline)) {
      setDiscard("edit");
      return;
    }
    setEditOpen(false);
  }

  /** Shared by the form and the restart guard: persists the open draft. */
  async function persistCreate(): Promise<void> {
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
    const created = await mutations.createMemory(input);
    setCreateOpen(false);
    setCreateDraft(EMPTY_DRAFT);
    setOffset(0);
    toast.notify({
      tone: "success",
      message: t("memories.created", { id: shortId(created.id) }),
    });
    await openMemory(created.id);
  }

  async function handleCreate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!createDraft.content.trim()) {
      setFormError(t("memories.contentRequired"));
      return;
    }
    setBusy("create");
    setFormError(null);
    try {
      await persistCreate();
    } catch (error) {
      // The dialog stays open with every entered value.
      setFormError(String(error));
    } finally {
      setBusy(null);
    }
  }

  /** Shared by the form and the restart guard: persists the edited draft. */
  async function persistUpdate(): Promise<void> {
    if (!selectedId) throw new Error(t("memories.noSelectionTitle"));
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
      expectedRevision: editBaseRevision,
    };
    const updated = await mutations.updateMemory(selectedId, patch);
    setEditBaseRevision(updated.revision);
    setEditOpen(false);
    setHasConflict(false);
    toast.notify({ tone: "success", message: t("memories.saved") });
    await openMemory(selectedId);
  }

  async function handleUpdate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!selectedId) return;
    if (!editDraft.content.trim()) {
      setFormError(t("memories.contentRequired"));
      return;
    }
    setBusy("update");
    setFormError(null);
    try {
      await persistUpdate();
    } catch (error) {
      const message = String(error);
      if (/changed since/i.test(message)) setHasConflict(true);
      setFormError(message);
    } finally {
      setBusy(null);
    }
  }

  /** Discard this draft and continue from the newest stored revision. */
  async function reloadConflict() {
    if (!selectedId) return;
    try {
      const fresh = await api.getMemory(selectedId);
      setDetail(fresh);
      setEditDraft({
        kind: fresh.memory.kind,
        content: fresh.memory.content,
        abstraction: fresh.memory.abstraction ?? "",
        tags: fresh.memory.tags,
        cueAnchors: fresh.memory.cue_anchors,
        confidence: String(fresh.memory.confidence),
        verification: fresh.memory.verification,
        importance: String(fresh.memory.importance),
        note: "",
      });
      setEditBaseRevision(fresh.memory.revision);
      setHasConflict(false);
      setFormError(null);
    } catch (error) {
      setFormError(String(error));
    }
  }

  async function archiveSelected() {
    if (!selectedId) return;
    setBusy("archive");
    const previous = memories;
    // Optimistic update; rolled back if the backend rejects the write.
    setMemories((current) =>
      current.map((item) =>
        item.id === selectedId
          ? { ...item, archived_at: new Date().toISOString() }
          : item,
      ),
    );
    try {
      await mutations.archiveMemory(selectedId);
      setConfirm(null);
      toast.notify({ tone: "success", message: t("memories.archived") });
      await loadMemories();
      await openMemory(selectedId);
    } catch (error) {
      setMemories(previous);
      toast.notify({ tone: "error", message: String(error) });
    } finally {
      setBusy(null);
    }
  }

  async function restoreMemory(id: string) {
    setBusy("restore");
    try {
      await mutations.restoreMemory(id, t("memories.restoreNote"));
      toast.notify({ tone: "success", message: t("memories.restored") });
      await loadMemories();
      await openMemory(id);
    } catch (error) {
      toast.notify({ tone: "error", message: String(error) });
    } finally {
      setBusy(null);
    }
  }

  async function restoreSelected() {
    if (selectedId) await restoreMemory(selectedId);
  }

  /** Row actions for the shared context menu; the list stays a plain list. */
  function memoryContextEntries(event: ContextMenuEvent): ContextMenuEntry[] {
    const target =
      event.target instanceof Element
        ? event.target.closest<HTMLElement>("[data-memory-id]")
        : null;
    const id = target?.dataset.memoryId;
    const item = id ? memories.find((memory) => memory.id === id) : undefined;
    const refresh: ContextMenuEntry = {
      id: "refresh",
      label: t("common.refresh"),
      onSelect: () => void loadMemories(),
    };
    if (!id || !item) return [refresh];
    return [
      {
        id: "open",
        label: t("memories.openDetails"),
        onSelect: () => void openMemory(id),
      },
      item.archived_at
        ? {
            id: "restore",
            label: t("memories.restore"),
            onSelect: () => void restoreMemory(id),
          }
        : {
            id: "archive",
            label: t("memories.archive"),
            onSelect: () => {
              // The confirmation dialog renders after this state update and
              // therefore acts on the row that was right-clicked.
              setSelectedId(id);
              setConfirm("archive");
            },
          },
      {
        id: "delete",
        label: t("memories.delete"),
        danger: true,
        separatorBefore: true,
        onSelect: () => {
          setSelectedId(id);
          setConfirm("delete");
        },
      },
      { ...refresh, separatorBefore: true },
    ];
  }

  async function deleteSelected() {
    if (!selectedId) return;
    setBusy("delete");
    try {
      await mutations.deleteMemory(selectedId);
      setConfirm(null);
      setSelectedId(null);
      setDetail(null);
      toast.notify({ tone: "success", message: t("memories.deleted") });
      await loadMemories();
    } catch (error) {
      toast.notify({ tone: "error", message: String(error) });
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
        actions={<Button onClick={openCreate}>{t("memories.capture")}</Button>}
      />

      <Card>
        <SavedViews
          config={{
            version: 1,
            kind,
            verification,
            tag,
            includeArchived,
          }}
          onApply={(view) => {
            setKind(view.kind as MemoryKind | "");
            setVerification(view.verification as VerificationStatus | "");
            setTagInput(view.tag);
            setTag(view.tag);
            setIncludeArchived(view.includeArchived);
            setOffset(0);
          }}
        />
        <div className="knowledge-toolbar">
          <Field label={t("common.tag")}>
            <input
              value={tagInput}
              placeholder={t("memories.tagPlaceholder")}
              onChange={(event) => setTagInput(event.target.value)}
            />
          </Field>
          <div className="grow" />
          <button
            type="button"
            className="button button-ghost"
            aria-expanded={showFilters}
            onClick={() => setShowFilters((value) => !value)}
          >
            {t("common.filters")}
          </button>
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
          <Button variant="ghost" onClick={() => void loadMemories()} disabled={listLoading}>
            {listLoading ? t("common.refreshing") : t("common.refresh")}
          </Button>
        </div>
        {showFilters ? (
          <div className="toolbar" style={{ marginTop: 12 }}>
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
          </div>
        ) : null}
      </Card>

      <Card
        title={t("memories.listTitle")}
        actions={
          <>
            <MemoryCollectionSummary
              memoryIds={memories.map((item) => item.id)}
              onCreated={() => void loadMemories()}
            />
            <Badge>{listLoading ? "…" : memories.length}</Badge>
          </>
        }
      >
        {listError ? (
          <div className="stack-tight">
            <ErrorBanner message={listError} />
            <div className="row-actions">
              <Button variant="ghost" onClick={() => void loadMemories()}>
                {t("common.retry")}
              </Button>
            </div>
          </div>
        ) : null}

        {listLoading && memories.length === 0 ? (
          <Loading label={t("memories.loading")} />
        ) : memories.length === 0 ? (
          <EmptyState
            title={t("memories.emptyTitle")}
            description={t("memories.emptyDescription")}
          />
        ) : (
          <ContextMenu
            label={t("memories.rowActions")}
            entries={memoryContextEntries}
          >
            <div className="list" aria-busy={listLoading}>
              {memories.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  data-memory-id={item.id}
                  className={`memory-row${selectedId === item.id ? " active" : ""}`}
                  onClick={() => void openMemory(item.id)}
                  aria-haspopup="dialog"
                >
                  <span className="memory-row-meta">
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
          </ContextMenu>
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

      <SidePanel
        open={selectedId !== null}
        title={t("memories.detailPanelTitle")}
        subtitle={
          memory
            ? `${shortId(memory.id)} · ${t("common.revision")} ${memory.revision}`
            : undefined
        }
        onClose={() => {
          setSelectedId(null);
          setDetail(null);
          setDetailError(null);
        }}
        actions={
          memory ? (
            <Button variant="ghost" onClick={openEdit} disabled={busy !== null}>
              {t("memories.edit")}
            </Button>
          ) : undefined
        }
      >
        {detailLoading && !detail ? (
          <Loading label={t("memories.detailLoading")} />
        ) : detailError ? (
          <div className="stack-tight">
            <ErrorBanner message={detailError} />
            {selectedId ? (
              <Button variant="ghost" onClick={() => void openMemory(selectedId)}>
                {t("common.retry")}
              </Button>
            ) : null}
          </div>
        ) : detail && memory ? (
          <div className="detail-stack">
            <div className="badge-row">
              <Badge tone={kindTone(memory.kind)}>{t(`memoryKind.${memory.kind}`)}</Badge>
              <Badge tone={verificationTone(memory.verification)}>
                {t(`verification.${memory.verification}`)}
              </Badge>
              {memory.archived_at ? (
                <Badge tone="warn">{t("common.archived")}</Badge>
              ) : null}
            </div>

            <div className="detail-lead">{memory.content}</div>
            {memory.abstraction ? <p className="muted">{memory.abstraction}</p> : null}

            <div className="score-row">
              <ScoreBar label={t("common.confidence")} value={memory.confidence} />
              <ScoreBar label={t("common.importance")} value={memory.importance} />
            </div>

            <div className="detail-toolbar">
              {memory.archived_at ? (
                <Button
                  variant="ghost"
                  onClick={() => void restoreSelected()}
                  disabled={busy !== null}
                >
                  {busy === "restore" ? t("memories.restoring") : t("memories.restore")}
                </Button>
              ) : (
                <Button
                  variant="ghost"
                  onClick={() => setConfirm("archive")}
                  disabled={busy !== null}
                >
                  {t("memories.archive")}
                </Button>
              )}
              <Button
                variant="danger"
                onClick={() => setConfirm("delete")}
                disabled={busy !== null}
              >
                {t("memories.delete")}
              </Button>
            </div>

            <MemoryAiAssist
              memory={memory}
              onApplied={() => {
                if (selectedId) void openMemory(selectedId);
              }}
              onCreated={() => void loadMemories()}
            />

            {memory.tags.length > 0 ? (
              <div className="detail-section">
                <h3 className="section-title">{t("common.tags")}</h3>
                <TagList tags={memory.tags} />
              </div>
            ) : null}

            {memory.cue_anchors.length > 0 ? (
              <div className="detail-section">
                <h3 className="section-title">{t("common.cueAnchors")}</h3>
                <TagList tags={memory.cue_anchors} />
              </div>
            ) : null}

            <MemoryOrganization itemKind="memory" itemId={memory.id} />

            <RelatedKnowledgePanel
              memoryId={memory.id}
              onOpenMemory={(id) => void openMemory(id)}
            />

            <div className="detail-section">
              <h3 className="section-title">{t("memories.provenance")}</h3>
              {detail.sources.length === 0 ? (
                <p className="muted">{t("memories.noSources")}</p>
              ) : (
                <div className="list">
                  {detail.sources.map((source) => (
                    <div className="list-item" key={source.id}>
                      <div className="muted mono small">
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

            <details className="disclosure">
              <summary>{t("memories.details")}</summary>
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
                <DetailRow label={t("memories.archivedAt")}>
                  {date(memory.archived_at)}
                </DetailRow>
                <DetailRow label={t("common.revision")}>{memory.revision}</DetailRow>
              </DetailList>
              <h3 className="section-title">{t("common.metadata")}</h3>
              <JsonBlock value={memory.metadata} />
            </details>

            <details className="disclosure">
              <summary>
                {t("memories.history")} ({detail.revisions.length})
              </summary>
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
            </details>
          </div>
        ) : (
          <EmptyState title={t("memories.notFound")} />
        )}
      </SidePanel>

      <Dialog
        open={createOpen}
        title={t("memories.captureTitle")}
        description={t("memories.captureDescription")}
        onClose={requestCloseCreate}
        busy={busy === "create"}
        footer={
          <>
            <Button
              variant="ghost"
              onClick={requestCloseCreate}
              disabled={busy !== null}
            >
              {t("common.cancel")}
            </Button>
            <button
              type="submit"
              form="memory-create-form"
              className="button button-primary"
              disabled={busy !== null}
            >
              {busy === "create" ? t("common.creating") : t("memories.create")}
            </button>
          </>
        }
      >
        <form id="memory-create-form" onSubmit={handleCreate} className="form-stack">
          {formError ? <ErrorBanner message={formError} /> : null}
          <MemoryFields
            idPrefix="memory-create"
            draft={createDraft}
            onChange={setCreateDraft}
            mode="create"
            disabled={busy !== null}
          />
        </form>
      </Dialog>

      <Dialog
        open={editOpen}
        title={t("memories.editTitle")}
        description={t("memories.editDescription")}
        onClose={requestCloseEdit}
        busy={busy === "update"}
        size="large"
        footer={
          <>
            <Button
              variant="ghost"
              onClick={requestCloseEdit}
              disabled={busy !== null}
            >
              {t("common.cancel")}
            </Button>
            <button
              type="submit"
              form="memory-edit-form"
              className="button button-primary"
              disabled={busy !== null}
            >
              {busy === "update" ? t("common.saving") : t("common.saveChanges")}
            </button>
          </>
        }
      >
        <form id="memory-edit-form" onSubmit={handleUpdate} className="form-stack">
          {hasConflict ? (
            <div className="inline-warning" role="alert">
              <strong>{t("memories.conflictTitle")}</strong>
              <span>{t("memories.conflictDescription")}</span>
              <div className="row-actions push-right">
                <Button variant="ghost" onClick={() => void reloadConflict()}>
                  {t("memories.reload")}
                </Button>
              </div>
            </div>
          ) : null}
          {formError && !hasConflict ? (
            <ErrorBanner message={formError} />
          ) : null}
          <MemoryFields
            idPrefix="memory-edit"
            draft={editDraft}
            onChange={setEditDraft}
            mode="edit"
            disabled={busy !== null}
          />
        </form>
      </Dialog>

      <ConfirmDialog
        open={confirm === "archive"}
        title={t("memories.archiveTitle")}
        description={t("memories.archiveDescription")}
        confirmLabel={t("memories.archiveConfirm")}
        tone="primary"
        busy={busy === "archive"}
        onCancel={() => setConfirm(null)}
        onConfirm={() => void archiveSelected()}
      />

      <ConfirmDialog
        open={confirm === "delete"}
        title={t("memories.deleteTitle")}
        description={t("memories.deleteDescription")}
        confirmLabel={t("memories.deleteConfirm")}
        busy={busy === "delete"}
        onCancel={() => setConfirm(null)}
        onConfirm={() => void deleteSelected()}
      />

      <ConfirmDialog
        open={discard !== null}
        title={t("memories.discardTitle")}
        description={t("memories.discardDescription")}
        confirmLabel={t("memories.discardConfirm")}
        onCancel={() => setDiscard(null)}
        onConfirm={() => {
          if (discard === "create") {
            setCreateOpen(false);
            setCreateDraft(EMPTY_DRAFT);
          } else if (discard === "edit") {
            setEditOpen(false);
          }
          setDiscard(null);
        }}
      />
    </>
  );
}

import { useEffect, useMemo, useState } from "react";
import { mutations } from "../mutations";
import type { Collection, Space } from "../types";
import { useI18n } from "../i18n";
import { ConfirmDialog } from "./ConfirmDialog";
import { Dialog } from "./Dialog";
import { Badge, Button, EmptyState, ErrorBanner, Field, Loading } from "./ui";
import { useToast } from "./Toast";

export interface OrganizationSelection {
  spaceId: string | null;
  collectionId: string | null;
}

type Editor =
  | { kind: "space"; mode: "create" | "rename"; id?: string }
  | {
      kind: "collection";
      mode: "create" | "rename";
      id?: string;
      spaceId: string;
      parentId: string | null;
    };

type PendingDelete = { kind: "space" | "collection"; id: string; name: string };

function CollectionNode({
  collection,
  depth,
  childrenOf,
  selectedId,
  onSelect,
}: {
  collection: Collection;
  depth: number;
  childrenOf: Map<string | null, Collection[]>;
  selectedId: string | null;
  onSelect: (collection: Collection) => void;
}) {
  const { t } = useI18n();
  const children = childrenOf.get(collection.id) ?? [];
  return (
    <>
      <button
        type="button"
        className={`org-row${selectedId === collection.id ? " active" : ""}`}
        style={{ paddingLeft: 14 + depth * 14 }}
        onClick={() => onSelect(collection)}
        aria-current={selectedId === collection.id ? "true" : undefined}
      >
        <span className="org-row-name">{collection.name}</span>
        {collection.archived_at ? (
          <Badge tone="warn">{t("common.archived")}</Badge>
        ) : null}
        <Badge tone="neutral">{collection.item_count}</Badge>
      </button>
      {children.map((child) => (
        <CollectionNode
          key={child.id}
          collection={child}
          depth={depth + 1}
          childrenOf={childrenOf}
          selectedId={selectedId}
          onSelect={onSelect}
        />
      ))}
    </>
  );
}

/**
 * Hierarchical navigator for spaces and collections. Every destructive action
 * copies the same promise: organization is removed, knowledge is kept.
 */
export function OrganizationTree({
  spaces,
  collections,
  loading,
  error,
  reload,
  selection,
  onSelect,
}: {
  spaces: Space[];
  collections: Collection[];
  loading: boolean;
  error: string | null;
  reload: () => void;
  selection: OrganizationSelection;
  onSelect: (selection: OrganizationSelection) => void;
}) {
  const { t } = useI18n();
  const toast = useToast();

  const [editor, setEditor] = useState<Editor | null>(null);
  const [draftName, setDraftName] = useState("");
  const [draftDescription, setDraftDescription] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<PendingDelete | null>(null);
  const [moving, setMoving] = useState<Collection | null>(null);
  const [moveSpace, setMoveSpace] = useState("");
  const [moveParent, setMoveParent] = useState("");

  // Keep a valid selection as the tree changes.
  useEffect(() => {
    if (spaces.length === 0) return;
    if (selection.spaceId && spaces.some((space) => space.id === selection.spaceId)) {
      return;
    }
    onSelect({ spaceId: spaces[0].id, collectionId: null });
  }, [spaces, selection.spaceId, onSelect]);

  const selectedSpace =
    spaces.find((space) => space.id === selection.spaceId) ?? null;
  const selectedCollection =
    collections.find((collection) => collection.id === selection.collectionId) ??
    null;

  const collectionsBySpace = useMemo(() => {
    const map = new Map<string, Map<string | null, Collection[]>>();
    for (const collection of collections) {
      let tree = map.get(collection.space_id);
      if (!tree) {
        tree = new Map();
        map.set(collection.space_id, tree);
      }
      const siblings = tree.get(collection.parent_id) ?? [];
      siblings.push(collection);
      tree.set(collection.parent_id, siblings);
    }
    return map;
  }, [collections]);

  function openCreateSpace() {
    setEditor({ kind: "space", mode: "create" });
    setDraftName("");
    setDraftDescription("");
    setFormError(null);
  }

  function openRename() {
    if (selectedCollection) {
      setEditor({
        kind: "collection",
        mode: "rename",
        id: selectedCollection.id,
        spaceId: selectedCollection.space_id,
        parentId: selectedCollection.parent_id,
      });
      setDraftName(selectedCollection.name);
      setDraftDescription(selectedCollection.description ?? "");
    } else if (selectedSpace) {
      setEditor({ kind: "space", mode: "rename", id: selectedSpace.id });
      setDraftName(selectedSpace.name);
      setDraftDescription(selectedSpace.description ?? "");
    }
    setFormError(null);
  }

  function openCreateCollection() {
    if (!selectedSpace) return;
    setEditor({
      kind: "collection",
      mode: "create",
      spaceId: selectedSpace.id,
      parentId: selectedCollection?.id ?? null,
    });
    setDraftName("");
    setDraftDescription("");
    setFormError(null);
  }

  async function submitEditor() {
    if (!editor) return;
    if (!draftName.trim()) {
      setFormError(t("common.requiredFields"));
      return;
    }
    setBusy(true);
    setFormError(null);
    try {
      if (editor.kind === "space") {
        if (editor.mode === "create") {
          const space = await mutations.spaceCreate(
            draftName.trim(),
            draftDescription.trim() || null,
          );
          onSelect({ spaceId: space.id, collectionId: null });
          toast.notify({ tone: "success", message: t("org.spaceCreated") });
        } else if (editor.id) {
          await mutations.spaceUpdate(editor.id, {
            name: draftName.trim(),
            description: draftDescription.trim(),
          });
          toast.notify({ tone: "success", message: t("org.spaceRenamed") });
        }
      } else if (editor.mode === "create") {
        const collection = await mutations.collectionCreate(
          editor.spaceId,
          editor.parentId,
          draftName.trim(),
          draftDescription.trim() || null,
        );
        onSelect({ spaceId: collection.space_id, collectionId: collection.id });
        toast.notify({ tone: "success", message: t("org.collectionCreated") });
      } else if (editor.id) {
        await mutations.collectionUpdate(editor.id, {
          name: draftName.trim(),
          description: draftDescription.trim(),
        });
        toast.notify({ tone: "success", message: t("org.collectionRenamed") });
      }
      setEditor(null);
    } catch (err) {
      // The dialog and every value stay available.
      setFormError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function toggleArchive() {
    try {
      if (selectedCollection) {
        await mutations.collectionUpdate(selectedCollection.id, {
          archived: !selectedCollection.archived_at,
        });
      } else if (selectedSpace) {
        await mutations.spaceUpdate(selectedSpace.id, {
          archived: !selectedSpace.archived_at,
        });
      }
      toast.notify({ tone: "success", message: t("org.updated") });
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    }
  }

  async function confirmDelete() {
    if (!pendingDelete) return;
    setBusy(true);
    try {
      if (pendingDelete.kind === "space") {
        await mutations.spaceDelete(pendingDelete.id);
        onSelect({ spaceId: null, collectionId: null });
      } else {
        await mutations.collectionDelete(pendingDelete.id);
        onSelect({ spaceId: selection.spaceId, collectionId: null });
      }
      toast.notify({ tone: "success", message: t("org.deleted") });
      setPendingDelete(null);
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  async function confirmMove() {
    if (!moving || !moveSpace) return;
    setBusy(true);
    try {
      await mutations.collectionMove(moving.id, {
        spaceId: moveSpace,
        parentId: moveParent || undefined,
        toRoot: !moveParent,
      });
      toast.notify({ tone: "success", message: t("org.moved") });
      setMoving(null);
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  const moveTargets = collections.filter(
    (collection) =>
      collection.space_id === moveSpace &&
      collection.id !== moving?.id &&
      collection.archived_at === null,
  );

  return (
    <section className="card org-tree" aria-label={t("org.title")}>
      <div className="card-head">
        <h2>{t("org.title")}</h2>
        <Button variant="ghost" onClick={openCreateSpace}>
          {t("org.newSpace")}
        </Button>
      </div>

      {loading && spaces.length === 0 ? <Loading /> : null}
      {error ? (
        <div className="stack-tight">
          <ErrorBanner message={error} />
          <Button variant="ghost" onClick={reload}>
            {t("common.retry")}
          </Button>
        </div>
      ) : null}

      {!loading && spaces.length === 0 ? (
        <EmptyState title={t("org.empty")} description={t("org.emptyHint")} />
      ) : null}

      <div className="org-list" role="tree" aria-label={t("org.title")}>
        {spaces.map((space) => {
          const tree = collectionsBySpace.get(space.id);
          const roots = tree?.get(null) ?? [];
          const total = collections.filter(
            (collection) => collection.space_id === space.id,
          ).length;
          return (
            <div key={space.id} role="treeitem" aria-expanded="true">
              <button
                type="button"
                className={`org-row org-space-row${
                  selection.spaceId === space.id && !selection.collectionId
                    ? " active"
                    : ""
                }`}
                onClick={() => onSelect({ spaceId: space.id, collectionId: null })}
              >
                <span className="org-space-mark" aria-hidden="true">
                  ▤
                </span>
                <span className="org-row-name">{space.name}</span>
                <Badge tone="neutral">{total}</Badge>
              </button>
              {roots.map((collection) => (
                <CollectionNode
                  key={collection.id}
                  collection={collection}
                  depth={1}
                  childrenOf={tree ?? new Map()}
                  selectedId={selection.collectionId}
                  onSelect={(next) =>
                    onSelect({ spaceId: next.space_id, collectionId: next.id })
                  }
                />
              ))}
            </div>
          );
        })}
      </div>

      <div className="org-actions">
        <Button variant="ghost" onClick={openCreateCollection} disabled={!selectedSpace}>
          {t("org.newCollection")}
        </Button>
        <Button
          variant="ghost"
          onClick={openRename}
          disabled={!selectedSpace && !selectedCollection}
        >
          {t("org.rename")}
        </Button>
        <Button
          variant="ghost"
          onClick={() => void toggleArchive()}
          disabled={!selectedSpace && !selectedCollection}
        >
          {(selectedCollection?.archived_at ?? selectedSpace?.archived_at)
            ? t("org.restore")
            : t("org.archive")}
        </Button>
        {selectedCollection ? (
          <Button
            variant="ghost"
            onClick={() => {
              setMoving(selectedCollection);
              setMoveSpace(selectedCollection.space_id);
              setMoveParent(selectedCollection.parent_id ?? "");
            }}
          >
            {t("org.move")}
          </Button>
        ) : null}
        <Button
          variant="ghost"
          onClick={() =>
            setPendingDelete(
              selectedCollection
                ? {
                    kind: "collection",
                    id: selectedCollection.id,
                    name: selectedCollection.name,
                  }
                : selectedSpace
                  ? { kind: "space", id: selectedSpace.id, name: selectedSpace.name }
                  : null,
            )
          }
          disabled={!selectedSpace && !selectedCollection}
        >
          {t("org.delete")}
        </Button>
      </div>

      <Dialog
        open={editor !== null}
        title={
          editor?.kind === "space"
            ? editor.mode === "create"
              ? t("org.createSpaceTitle")
              : t("org.renameSpaceTitle")
            : editor?.mode === "create"
              ? t("org.createCollectionTitle")
              : t("org.renameCollectionTitle")
        }
        description={
          editor?.kind === "collection" && editor.mode === "create"
            ? editor.parentId
              ? t("org.nestedHint")
              : t("org.rootHint")
            : undefined
        }
        onClose={() => setEditor(null)}
        busy={busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setEditor(null)} disabled={busy}>
              {t("common.cancel")}
            </Button>
            <button
              type="submit"
              form="organization-editor"
              className="button button-primary"
              disabled={busy}
            >
              {busy ? t("common.saving") : t("common.save")}
            </button>
          </>
        }
      >
        <form
          id="organization-editor"
          className="form-stack"
          onSubmit={(event) => {
            event.preventDefault();
            void submitEditor();
          }}
        >
          {formError ? <ErrorBanner message={formError} /> : null}
          <Field
            label={
              editor?.kind === "space" ? t("org.spaceName") : t("org.collectionName")
            }
          >
            <input
              autoFocus
              value={draftName}
              onChange={(event) => setDraftName(event.target.value)}
            />
          </Field>
          <Field label={t("org.description")}>
            <textarea
              rows={3}
              value={draftDescription}
              onChange={(event) => setDraftDescription(event.target.value)}
            />
          </Field>
        </form>
      </Dialog>

      <Dialog
        open={moving !== null}
        title={t("org.moveTitle")}
        description={t("org.moveHint")}
        onClose={() => setMoving(null)}
        busy={busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setMoving(null)} disabled={busy}>
              {t("common.cancel")}
            </Button>
            <Button onClick={() => void confirmMove()} disabled={busy || !moveSpace}>
              {t("org.move")}
            </Button>
          </>
        }
      >
        <div className="form-stack">
          <Field label={t("org.destinationSpace")}>
            <select
              value={moveSpace}
              onChange={(event) => {
                setMoveSpace(event.target.value);
                setMoveParent("");
              }}
            >
              {spaces.map((space) => (
                <option key={space.id} value={space.id}>
                  {space.name}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("org.parentCollection")}>
            <select
              value={moveParent}
              onChange={(event) => setMoveParent(event.target.value)}
            >
              <option value="">{t("org.root")}</option>
              {moveTargets.map((collection) => (
                <option key={collection.id} value={collection.id}>
                  {collection.name}
                </option>
              ))}
            </select>
          </Field>
        </div>
      </Dialog>

      <ConfirmDialog
        open={pendingDelete !== null}
        title={
          pendingDelete?.kind === "space"
            ? t("org.deleteSpaceTitle")
            : t("org.deleteCollectionTitle")
        }
        description={
          pendingDelete?.kind === "space"
            ? t("org.deleteSpaceDescription", { name: pendingDelete?.name ?? "" })
            : t("org.deleteCollectionDescription", { name: pendingDelete?.name ?? "" })
        }
        confirmLabel={t("org.delete")}
        busy={busy}
        onCancel={() => setPendingDelete(null)}
        onConfirm={() => void confirmDelete()}
      />
    </section>
  );
}

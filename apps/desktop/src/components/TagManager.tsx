import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { useEventVersion } from "../events";
import { mutations } from "../mutations";
import type { TagUsage } from "../types";
import { useI18n } from "../i18n";
import { ConfirmDialog } from "./ConfirmDialog";
import { Dialog } from "./Dialog";
import { Badge, Button, EmptyState, ErrorBanner, Field, Loading } from "./ui";
import { useToast } from "./Toast";

type Editor = { mode: "rename" | "merge"; tag: TagUsage };

/**
 * Tag maintenance. Rename, merge and delete never edit a memory: they only
 * change which tag rows the memories point at.
 */
export function TagManager() {
  const { t } = useI18n();
  const toast = useToast();
  const [tags, setTags] = useState<TagUsage[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [editor, setEditor] = useState<Editor | null>(null);
  const [draft, setDraft] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState<TagUsage | null>(null);

  const version = useEventVersion({ resources: ["tag", "memory", "vault"] });

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setTags(await api.tagsUsage());
      setError(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  useEffect(() => {
    if (selected && !tags.some((tag) => tag.name === selected)) setSelected(null);
  }, [tags, selected]);

  function open(mode: "rename" | "merge", tag: TagUsage) {
    setEditor({ mode, tag });
    setDraft(mode === "rename" ? tag.name : "");
    setFormError(null);
  }

  async function submit() {
    if (!editor) return;
    if (!draft.trim()) {
      setFormError(t("common.requiredFields"));
      return;
    }
    setBusy(true);
    setFormError(null);
    try {
      if (editor.mode === "rename") {
        await mutations.tagRename(editor.tag.name, draft.trim());
        toast.notify({ tone: "success", message: t("tags.renamed") });
      } else {
        await mutations.tagMerge(editor.tag.name, draft.trim());
        toast.notify({ tone: "success", message: t("tags.merged") });
      }
      setEditor(null);
      setSelected(null);
    } catch (err) {
      // Duplicate names and invalid targets keep the dialog open.
      setFormError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function confirmDelete() {
    if (!deleting) return;
    setBusy(true);
    try {
      await mutations.tagDelete(deleting.name);
      toast.notify({ tone: "success", message: t("tags.deleted") });
      setDeleting(null);
      setSelected(null);
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  const selectedTag = tags.find((tag) => tag.name === selected) ?? null;

  return (
    <section className="card" aria-label={t("tags.title")}>
      <div className="card-head">
        <h2>{t("tags.title")}</h2>
        <Badge>{tags.length}</Badge>
      </div>
      {loading && tags.length === 0 ? <Loading /> : null}
      {error ? <ErrorBanner message={error} /> : null}
      {!loading && tags.length === 0 ? (
        <EmptyState title={t("tags.empty")} description={t("tags.emptyHint")} />
      ) : null}
      <ul className="entity-list" aria-label={t("tags.title")}>
        {tags.map((tag) => (
          <li key={tag.name}>
            <button
              type="button"
              className={`entity-item tag-row${
                selected === tag.name ? " active" : ""
              }`}
              aria-pressed={selected === tag.name}
              onClick={() =>
                setSelected(selected === tag.name ? null : tag.name)
              }
            >
              <span>#{tag.name}</span>
              <Badge tone={tag.memories === 0 ? "warn" : "neutral"}>
                {tag.memories === 0
                  ? t("tags.unused")
                  : t("tags.usage", { count: tag.memories })}
              </Badge>
            </button>
          </li>
        ))}
      </ul>

      {selectedTag ? (
        <div className="org-actions">
          <Button variant="ghost" onClick={() => open("rename", selectedTag)}>
            {t("tags.rename")}
          </Button>
          <Button variant="ghost" onClick={() => open("merge", selectedTag)}>
            {t("tags.merge")}
          </Button>
          <Button variant="ghost" onClick={() => setDeleting(selectedTag)}>
            {t("tags.delete")}
          </Button>
        </div>
      ) : null}

      <Dialog
        open={editor !== null}
        title={
          editor?.mode === "rename" ? t("tags.renameTitle") : t("tags.mergeTitle")
        }
        description={
          editor?.mode === "rename"
            ? t("tags.renameHint")
            : t("tags.mergeHint", { from: editor?.tag.name ?? "" })
        }
        onClose={() => setEditor(null)}
        busy={busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setEditor(null)} disabled={busy}>
              {t("common.cancel")}
            </Button>
            <Button onClick={() => void submit()} disabled={busy}>
              {busy ? t("common.saving") : t("common.save")}
            </Button>
          </>
        }
      >
        <div className="form-stack">
          {formError ? <ErrorBanner message={formError} /> : null}
          <Field
            label={
              editor?.mode === "rename" ? t("tags.newName") : t("tags.mergeInto")
            }
            hint={
              editor?.mode === "rename"
                ? t("tags.renameHint")
                : t("tags.mergeIntoHint")
            }
          >
            <input
              autoFocus
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
            />
          </Field>
        </div>
      </Dialog>

      <ConfirmDialog
        open={deleting !== null}
        title={t("tags.deleteTitle")}
        description={t("tags.deleteDescription", {
          name: deleting?.name ?? "",
        })}
        confirmLabel={t("tags.delete")}
        busy={busy}
        onCancel={() => setDeleting(null)}
        onConfirm={() => void confirmDelete()}
      />
    </section>
  );
}

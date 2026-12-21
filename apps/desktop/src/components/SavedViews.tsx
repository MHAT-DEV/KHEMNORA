import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { useEventVersion } from "../events";
import { mutations } from "../mutations";
import type { SavedView } from "../types";
import { useI18n } from "../i18n";
import { ConfirmDialog } from "./ConfirmDialog";
import { Dialog } from "./Dialog";
import { Badge, Button, ErrorBanner, Field } from "./ui";
import { useToast } from "./Toast";

export interface KnowledgeViewConfig {
  version: 1;
  kind: string;
  verification: string;
  tag: string;
  includeArchived: boolean;
}

/**
 * Persistent filters for the knowledge list. The backend stores the JSON
 * opaquely; this component owns its shape and rejects versions it cannot read.
 */
export function SavedViews({
  config,
  onApply,
}: {
  config: KnowledgeViewConfig;
  onApply: (config: KnowledgeViewConfig) => void;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [views, setViews] = useState<SavedView[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [saveOpen, setSaveOpen] = useState(false);
  const [name, setName] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState<SavedView | null>(null);

  const version = useEventVersion({ resources: ["savedView", "vault"] });

  const load = useCallback(async () => {
    try {
      setViews(await api.savedViews("knowledge"));
      setError(null);
    } catch (err) {
      setError(String(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  function apply(view: SavedView) {
    const value = view.config as Partial<KnowledgeViewConfig> | null;
    if (!value || value.version !== 1) {
      toast.notify({ tone: "warning", message: t("views.invalid") });
      return;
    }
    onApply({
      version: 1,
      kind: typeof value.kind === "string" ? value.kind : "",
      verification: typeof value.verification === "string" ? value.verification : "",
      tag: typeof value.tag === "string" ? value.tag : "",
      includeArchived: Boolean(value.includeArchived),
    });
  }

  async function save() {
    if (!name.trim()) {
      setFormError(t("common.requiredFields"));
      return;
    }
    setBusy(true);
    setFormError(null);
    try {
      await mutations.savedViewCreate(name.trim(), "knowledge", config);
      toast.notify({ tone: "success", message: t("views.saved") });
      setSaveOpen(false);
      setName("");
      await load();
    } catch (err) {
      // A duplicate name keeps the dialog and the value.
      setFormError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function confirmDelete() {
    if (!deleting) return;
    setBusy(true);
    try {
      await mutations.savedViewDelete(deleting.id, "knowledge");
      toast.notify({ tone: "success", message: t("views.deleted") });
      setDeleting(null);
      await load();
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="saved-views" aria-label={t("views.title")}>
      <span className="saved-views-label">{t("views.title")}</span>
      {views.length === 0 ? (
        <span className="muted small">{t("views.empty")}</span>
      ) : (
        views.map((view) => (
          <span className="view-chip" key={view.id}>
            <button
              type="button"
              className="view-chip-apply"
              onClick={() => apply(view)}
              title={t("views.apply")}
            >
              {view.name}
            </button>
            <button
              type="button"
              className="view-chip-remove"
              aria-label={t("views.deleteNamed", { name: view.name })}
              onClick={() => setDeleting(view)}
            >
              ×
            </button>
          </span>
        ))
      )}
      <Button variant="ghost" onClick={() => setSaveOpen(true)}>
        {t("views.save")}
      </Button>
      {error ? <ErrorBanner message={error} /> : null}

      <Dialog
        open={saveOpen}
        title={t("views.saveTitle")}
        description={t("views.saveHint")}
        onClose={() => setSaveOpen(false)}
        busy={busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setSaveOpen(false)} disabled={busy}>
              {t("common.cancel")}
            </Button>
            <Button onClick={() => void save()} disabled={busy}>
              {busy ? t("common.saving") : t("views.save")}
            </Button>
          </>
        }
      >
        <div className="form-stack">
          {formError ? <ErrorBanner message={formError} /> : null}
          <Field label={t("views.name")}>
            <input
              autoFocus
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </Field>
          <div className="pill-row">
            <Badge>{t("views.currentFilters")}</Badge>
            {config.kind ? <Badge tone="info">{config.kind}</Badge> : null}
            {config.verification ? (
              <Badge tone="info">{config.verification}</Badge>
            ) : null}
            {config.tag ? <Badge tone="neutral">#{config.tag}</Badge> : null}
            {config.includeArchived ? (
              <Badge tone="warn">{t("common.includeArchived")}</Badge>
            ) : null}
          </div>
        </div>
      </Dialog>

      <ConfirmDialog
        open={deleting !== null}
        title={t("views.deleteTitle")}
        description={t("views.deleteDescription", { name: deleting?.name ?? "" })}
        confirmLabel={t("views.delete")}
        busy={busy}
        onCancel={() => setDeleting(null)}
        onConfirm={() => void confirmDelete()}
      />
    </div>
  );
}

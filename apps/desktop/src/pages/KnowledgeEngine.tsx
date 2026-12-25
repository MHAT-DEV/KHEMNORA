import { useCallback, useEffect, useState, type FormEvent } from "react";
import { api } from "../api";
import { ConfirmButton } from "../components/ConfirmButton";
import { Notice } from "../components/Notice";
import { useToast } from "../components/Toast";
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
import type {
  KnowledgeDocumentView,
  KnowledgeEngineStatus,
  KnowledgePackView,
  KnowledgeSearchResult,
  KnowledgeSourceStatus,
} from "../types";

export default function KnowledgeEngine() {
  const { t } = useI18n();
  const toast = useToast();
  const [status, setStatus] = useState<KnowledgeEngineStatus | null>(null);
  const [sources, setSources] = useState<KnowledgeSourceStatus[]>([]);
  const [packs, setPacks] = useState<KnowledgePackView[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [origin, setOrigin] = useState("");
  const [name, setName] = useState("");
  const [reference, setReference] = useState("");
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<KnowledgeSearchResult | null>(null);
  const [document, setDocument] = useState<KnowledgeDocumentView | null>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      const [nextStatus, nextSources, nextPacks] = await Promise.all([
        api.knowledgeStatus(),
        api.knowledgeSources(),
        api.knowledgePacks(),
      ]);
      setStatus(nextStatus);
      setSources(nextSources);
      setPacks(nextPacks);
    } catch (loadError) {
      setError(String(loadError));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function run(label: string, action: () => Promise<unknown>) {
    setBusy(label);
    setError(null);
    try {
      await action();
      await load();
      toast.notify({ tone: "success", message: t("knowledgeEngine.refresh") });
    } catch (actionError) {
      setError(`${t("knowledgeEngine.actionsError")}: ${String(actionError)}`);
    } finally {
      setBusy(null);
    }
  }

  async function addSource(event: FormEvent) {
    event.preventDefault();
    const trimmed = origin.trim();
    if (!trimmed) return;
    await run("add", async () => {
      await api.knowledgeAddSource({
        origin: trimmed,
        name: name.trim() || null,
        reference: reference.trim() || null,
      });
      setOrigin("");
      setName("");
      setReference("");
    });
  }

  async function search(event: FormEvent) {
    event.preventDefault();
    const text = query.trim();
    if (!text) return;
    setBusy("search");
    setError(null);
    try {
      setResults(await api.knowledgeSearch({ text, mode: "hybrid", limit: 10 }));
    } catch (searchError) {
      setError(String(searchError));
    } finally {
      setBusy(null);
    }
  }

  async function openDocument(sourceId: string, path: string) {
    setBusy("read");
    setError(null);
    try {
      setDocument(await api.knowledgeRead(sourceId, path));
    } catch (readError) {
      setError(String(readError));
    } finally {
      setBusy(null);
    }
  }

  if (loading) return <Loading label={t("common.loading")} />;

  return (
    <div className="stack">
      <PageHeader
        title={t("knowledgeEngine.title")}
        subtitle={t("knowledgeEngine.subtitle")}
        actions={
          <div className="row-actions">
            <Button variant="ghost" onClick={() => void load()} disabled={busy !== null}>
              {t("knowledgeEngine.refresh")}
            </Button>
            <Button
              variant="ghost"
              disabled={busy !== null}
              onClick={() =>
                void run("verify-all", async () => {
                  const reports = await api.knowledgeVerifyAll();
                  if (reports.some((report) => !report.ok)) {
                    throw new Error(
                      reports
                        .filter((report) => !report.ok)
                        .map((report) => `${report.source_id}: ${report.message}`)
                        .join("; "),
                    );
                  }
                })
              }
            >
              {t("knowledgeEngine.verifyAll")}
            </Button>
            <Button
              variant="ghost"
              disabled={busy !== null}
              onClick={() => void run("recover", () => api.knowledgeRecover())}
            >
              {t("knowledgeEngine.recover")}
            </Button>
          </div>
        }
      />

      {error ? <ErrorBanner message={error} /> : null}

      <Card title={t("knowledgeEngine.statusTitle")}>
        {status ? (
          <>
            <div className="badge-row">
              <Badge tone={status.read_only_engine ? "good" : "bad"}>
                {t("knowledgeEngine.readOnly")}
              </Badge>
              <Badge tone={status.read_only_enforced ? "good" : "bad"}>
                {t("knowledgeEngine.enforced")}
              </Badge>
            </div>
            <dl className="kv">
              <dt>{t("knowledgeEngine.root")}</dt>
              <dd className="mono-small">{status.root}</dd>
              <dt>{t("knowledgeEngine.sources")}</dt>
              <dd>
                {status.source_count} / {status.enabled_sources} {t("knowledgeEngine.enabled")}
              </dd>
              <dt>{t("knowledgeEngine.documents")}</dt>
              <dd>{status.document_count}</dd>
              <dt>{t("knowledgeEngine.symbols")}</dt>
              <dd>{status.symbol_count}</dd>
              <dt>{t("knowledgeEngine.chunks")}</dt>
              <dd>{status.chunk_count}</dd>
              <dt>{t("knowledgeEngine.designTokens")}</dt>
              <dd>{status.design_token_count}</dd>
              <dt>{t("knowledgeEngine.snapshots")}</dt>
              <dd>{status.snapshot_count}</dd>
            </dl>
          </>
        ) : (
          <EmptyState title={t("knowledgeEngine.statusTitle")} />
        )}
      </Card>

      <Card title={t("knowledgeEngine.addTitle")}>
        <p className="muted">{t("knowledgeEngine.addHint")}</p>
        <form className="stack" onSubmit={(event) => void addSource(event)}>
          <div className="grid grid-3">
            <Field label={t("knowledgeEngine.origin")}>
              <input
                value={origin}
                onChange={(event) => setOrigin(event.target.value)}
                placeholder={t("knowledgeEngine.originPlaceholder")}
                disabled={busy !== null}
                required
              />
            </Field>
            <Field label={t("knowledgeEngine.name")}>
              <input
                value={name}
                onChange={(event) => setName(event.target.value)}
                disabled={busy !== null}
              />
            </Field>
            <Field label={t("knowledgeEngine.reference")}>
              <input
                value={reference}
                onChange={(event) => setReference(event.target.value)}
                disabled={busy !== null}
              />
            </Field>
          </div>
          <div className="row-actions">
            <Button type="submit" disabled={busy !== null || origin.trim().length === 0}>
              {busy === "add" ? t("knowledgeEngine.adding") : t("knowledgeEngine.add")}
            </Button>
          </div>
        </form>
      </Card>

      <Card title={t("knowledgeEngine.sourcesTitle")}>
        {sources.length === 0 ? (
          <EmptyState
            title={t("knowledgeEngine.empty")}
            description={t("knowledgeEngine.emptyDescription")}
          />
        ) : (
          <div className="stack">
            {sources.map((view) => (
              <div className="card" key={view.source.source_id}>
                <div className="row-actions">
                  <strong>{view.source.name}</strong>
                  <Badge tone={view.integrity_ok ? "good" : "bad"}>
                    {view.integrity_ok
                      ? t("knowledgeEngine.integrityOk")
                      : t("knowledgeEngine.integrityFailed")}
                  </Badge>
                  <Badge tone={view.read_only ? "good" : "bad"}>
                    {t("knowledgeEngine.readOnlyBadge")}
                  </Badge>
                  {!view.source.enabled ? <Badge>{t("knowledgeEngine.disabled")}</Badge> : null}
                </div>
                <p className="mono-small">{view.source.origin}</p>
                <p className="muted small">
                  {view.source.source_id} · {t("knowledgeEngine.revision")}:{" "}
                  {view.revision ?? "-"} · {t("knowledgeEngine.generation")}:{" "}
                  {view.generation ?? "-"} · {view.detail}
                </p>
                {view.source.last_error ? (
                  <Notice tone="bad">{view.source.last_error}</Notice>
                ) : null}
                <div className="row-actions">
                  <Button
                    variant="ghost"
                    disabled={busy !== null}
                    onClick={() =>
                      void run("update", () => api.knowledgeUpdateSource(view.source.source_id))
                    }
                  >
                    {t("knowledgeEngine.update")}
                  </Button>
                  <Button
                    variant="ghost"
                    disabled={busy !== null}
                    onClick={() =>
                      void run("verify", () => api.knowledgeVerifySource(view.source.source_id))
                    }
                  >
                    {t("knowledgeEngine.verify")}
                  </Button>
                  <Button
                    variant="ghost"
                    disabled={busy !== null}
                    onClick={() =>
                      void run("rebuild", () => api.knowledgeRebuildSource(view.source.source_id))
                    }
                  >
                    {t("knowledgeEngine.rebuild")}
                  </Button>
                  {view.can_rollback ? (
                    <Button
                      variant="ghost"
                      disabled={busy !== null}
                      onClick={() =>
                        void run("rollback", () =>
                          api.knowledgeRollbackSource(view.source.source_id),
                        )
                      }
                    >
                      {t("knowledgeEngine.rollback")}
                    </Button>
                  ) : null}
                  <Button
                    variant="ghost"
                    disabled={busy !== null}
                    onClick={() =>
                      void run("toggle", () =>
                        api.knowledgeSetSourceEnabled(
                          view.source.source_id,
                          !view.source.enabled,
                        ),
                      )
                    }
                  >
                    {view.source.enabled
                      ? t("knowledgeEngine.disable")
                      : t("knowledgeEngine.enable")}
                  </Button>
                  <ConfirmButton
                    disabled={busy !== null}
                    confirmLabel={t("knowledgeEngine.removeConfirm")}
                    onConfirm={() =>
                      void run("remove", () => api.knowledgeRemoveSource(view.source.source_id))
                    }
                  >
                    {t("knowledgeEngine.remove")}
                  </ConfirmButton>
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>

      <Card title={t("knowledgeEngine.searchTitle")}>
        <form className="row-actions" onSubmit={(event) => void search(event)}>
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t("knowledgeEngine.searchPlaceholder")}
            aria-label={t("knowledgeEngine.searchTitle")}
            disabled={busy !== null}
          />
          <Button type="submit" disabled={busy !== null || query.trim().length === 0}>
            {t("knowledgeEngine.search")}
          </Button>
        </form>
        {results && results.hits.length === 0 ? (
          <EmptyState title={t("knowledgeEngine.noHits")} />
        ) : null}
        {results && results.hits.length > 0 ? (
          <div className="stack">
            {results.hits.map((hit) => (
              <div className="card" key={`${hit.provenance.source_id}:${hit.provenance.path}`}>
                <div className="row-actions">
                  <strong>{hit.title}</strong>
                  <Badge tone="warn">{t("knowledgeEngine.untrusted")}</Badge>
                  <span className="muted small">
                    {hit.provenance.source_id}:{hit.provenance.path}
                  </span>
                </div>
                <p className="muted small">
                  {t("knowledgeEngine.revision")}: {hit.provenance.revision} ·{" "}
                  {t("knowledgeEngine.generation")}: {hit.provenance.generation}
                </p>
                <pre className="mono-small">{hit.snippet}</pre>
                <Button
                  variant="ghost"
                  disabled={busy !== null}
                  onClick={() =>
                    void openDocument(hit.provenance.source_id, hit.provenance.path)
                  }
                >
                  {t("knowledgeEngine.open")}
                </Button>
              </div>
            ))}
          </div>
        ) : null}
      </Card>

      {document ? (
        <Card
          title={`${t("knowledgeEngine.document")}: ${document.provenance.path}`}
          actions={
            <Button variant="ghost" onClick={() => setDocument(null)}>
              {t("knowledgeEngine.close")}
            </Button>
          }
        >
          <div className="badge-row">
            <Badge tone="warn">{t("knowledgeEngine.untrusted")}</Badge>
            <Badge tone="good">{t("knowledgeEngine.readOnlyBadge")}</Badge>
          </div>
          <dl className="kv">
            <dt>{t("knowledgeEngine.provenance")}</dt>
            <dd className="mono-small">
              {document.provenance.source_name} · {document.provenance.origin} ·{" "}
              {document.provenance.revision}
            </dd>
            <dt>{t("knowledgeEngine.generation")}</dt>
            <dd>{document.provenance.generation}</dd>
          </dl>
          <pre className="mono-small">{document.content}</pre>
        </Card>
      ) : null}

      <Card title={t("knowledgeEngine.packsTitle")}>
        {packs.length === 0 ? (
          <EmptyState title={t("knowledgeEngine.packsEmpty")} />
        ) : (
          <div className="grid grid-2">
            {packs.map((pack) => (
              <div className="card" key={pack.pack.pack_id}>
                <div className="row-actions">
                  <strong>{pack.pack.name}</strong>
                  <Badge tone={pack.integrity_ok ? "good" : "bad"}>
                    {pack.integrity_ok
                      ? t("knowledgeEngine.integrityOk")
                      : t("knowledgeEngine.integrityFailed")}
                  </Badge>
                </div>
                <p className="muted">{pack.pack.description}</p>
                <p className="muted small">
                  {pack.pack.category} · {pack.pack.pack_type} ·{" "}
                  {pack.pack.license ?? "unknown"}
                </p>
              </div>
            ))}
          </div>
        )}
      </Card>
    </div>
  );
}

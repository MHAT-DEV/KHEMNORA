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
              <dt>{t("knowledgeEngine.schemaVersion")}</dt>
              <dd>
                {status.schema_version} / {status.extraction_schema_version}
              </dd>
              {status.extraction_strategy ? (
                <>
                  <dt>{t("knowledgeEngine.extractionStrategy")}</dt>
                  <dd className="mono-small">{status.extraction_strategy}</dd>
                </>
              ) : null}
              {status.parser_registry_version ? (
                <>
                  <dt>{t("knowledgeEngine.parserRegistry")}</dt>
                  <dd className="mono-small">{status.parser_registry_version}</dd>
                </>
              ) : null}
              {status.supported_parsers && status.supported_parsers.length > 0 ? (
                <>
                  <dt>{t("knowledgeEngine.supportedParsers")}</dt>
                  <dd className="mono-small">{status.supported_parsers.join(", ")}</dd>
                </>
              ) : null}
            </dl>
            {status.embedding_provider ? (
              <div className="stack">
                <strong>{t("knowledgeEngine.extractionTitle")}</strong>
                <Notice tone={status.embedding_provider.learned ? "good" : "info"}>
                  {status.embedding_provider.learned
                    ? t("knowledgeEngine.embeddingLearned")
                    : t("knowledgeEngine.embeddingFallback")}
                </Notice>
                <dl className="kv">
                  <dt>{t("knowledgeEngine.embeddingProvider")}</dt>
                  <dd className="mono-small">{status.embedding_provider.provider}</dd>
                  <dt>{t("knowledgeEngine.embeddingModel")}</dt>
                  <dd className="mono-small">{status.embedding_provider.model_id}</dd>
                  <dt>{t("knowledgeEngine.embeddingDimensions")}</dt>
                  <dd>{status.embedding_provider.dimensions}</dd>
                  <dt>{t("knowledgeEngine.embeddingStatus")}</dt>
                  <dd className="mono-small">{status.embedding_provider.status}</dd>
                  {status.embedding_provider.status === "lazy_unloaded" ? (
                    <>
                      <dt>{t("knowledgeEngine.embeddingLazy")}</dt>
                      <dd>{t("knowledgeEngine.embeddingLazy")}</dd>
                    </>
                  ) : null}
                  {status.embedding_provider.fallback_reason ? (
                    <>
                      <dt>{t("knowledgeEngine.embeddingFallbackReason")}</dt>
                      <dd className="mono-small">
                        {status.embedding_provider.fallback_reason}
                      </dd>
                    </>
                  ) : null}
                  <dt>{t("knowledgeEngine.embeddingLimits")}</dt>
                  <dd className="mono-small">
                    {status.embedding_provider.max_input_chars} chars ·{" "}
                    {status.embedding_provider.max_batch} batch ·{" "}
                    {status.embedding_provider.max_concurrent_requests} concurrent
                  </dd>
                </dl>
                <p className="muted small">{t("knowledgeEngine.modelConfigHint")}</p>
              </div>
            ) : null}
            {status.cache ? (
              <div className="stack">
                <strong>{t("knowledgeEngine.cacheTitle")}</strong>
                <dl className="kv">
                  <dt>{t("knowledgeEngine.cacheShared")}</dt>
                  <dd>{status.cache.shared ? "yes" : "no"}</dd>
                  <dt>{t("knowledgeEngine.cacheEntries")}</dt>
                  <dd>
                    {status.cache.entries} / {status.cache.limit}
                  </dd>
                  <dt>{t("knowledgeEngine.cacheHits")}</dt>
                  <dd>{status.cache.hits}</dd>
                  <dt>{t("knowledgeEngine.cacheMisses")}</dt>
                  <dd>{status.cache.misses}</dd>
                  <dt>{t("knowledgeEngine.cacheEvictions")}</dt>
                  <dd>{status.cache.evictions}</dd>
                  <dt>{t("knowledgeEngine.cacheScopes")}</dt>
                  <dd>{status.cache.scopes}</dd>
                </dl>
              </div>
            ) : null}
            <Notice>{t("knowledgeEngine.limitationsBody")}</Notice>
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
                {view.source.last_stats ? (
                  <p className="muted small">
                    {t("knowledgeEngine.sourceCoverage")}:{" "}
                    {view.source.last_stats.ast_files ?? 0} {t("knowledgeEngine.astFiles")} ·{" "}
                    {view.source.last_stats.lexical_fallback_files ?? 0}{" "}
                    {t("knowledgeEngine.lexicalFallbackFiles")} ·{" "}
                    {view.source.last_stats.parser_failures ?? 0}{" "}
                    {t("knowledgeEngine.parserFailures")} ·{" "}
                    {view.source.last_stats.syntax_error_files ?? 0}{" "}
                    {t("knowledgeEngine.syntaxErrorFiles")} ·{" "}
                    {view.source.last_stats.reference_count ?? 0}{" "}
                    {t("knowledgeEngine.references")} ·{" "}
                    {view.source.last_stats.import_count ?? 0} {t("knowledgeEngine.imports")}
                  </p>
                ) : null}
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
                  {t("knowledgeEngine.generation")}: {hit.provenance.generation} ·{" "}
                  {t("knowledgeEngine.searchProvenance")}: {hit.provenance.index_revision} ·{" "}
                  {results?.cache_hit
                    ? t("knowledgeEngine.cacheHit")
                    : t("knowledgeEngine.cacheMiss")}
                  {hit.channels.length > 0
                    ? ` · ${t("knowledgeEngine.channels")}: ${hit.channels.join(", ")}`
                    : ""}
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
          {document.symbols.length > 0 ? (
            <div className="stack">
              <strong>{t("knowledgeEngine.symbols")}</strong>
              {document.symbols.slice(0, 40).map((symbol, index) => (
                <p key={`${symbol.name}:${symbol.line}:${index}`} className="muted small">
                  <span className="mono-small">{symbol.name}</span> ({symbol.kind}
                  {symbol.parent ? ` · ${t("knowledgeEngine.symbolParent")}: ${symbol.parent}` : ""}
                  {symbol.end_line
                    ? ` · ${t("knowledgeEngine.symbolRange")}: ${symbol.line}-${symbol.end_line}:${symbol.start_column ?? 0}-${symbol.end_column ?? 0}`
                    : ""}
                  {symbol.parser
                    ? ` · ${t("knowledgeEngine.symbolParser")}: ${symbol.parser}/${symbol.extraction ?? "lexical"}`
                    : ""}
                  )
                </p>
              ))}
            </div>
          ) : null}
          {document.references && document.references.length > 0 ? (
            <div className="stack">
              <strong>{t("knowledgeEngine.referencesTitle")}</strong>
              <p className="muted small mono-small">
                {document.references
                  .slice(0, 40)
                  .map((reference) => `${reference.name}@${reference.line}:${reference.column}`)
                  .join(", ")}
              </p>
            </div>
          ) : null}
          {document.imports && document.imports.length > 0 ? (
            <div className="stack">
              <strong>{t("knowledgeEngine.importsTitle")}</strong>
              <p className="muted small mono-small">
                {document.imports
                  .slice(0, 20)
                  .map((item) => `${item.kind}: ${item.module}@${item.line}`)
                  .join(" | ")}
              </p>
            </div>
          ) : null}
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

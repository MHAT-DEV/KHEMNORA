import { useEffect, useState } from "react";
import { api } from "../api";
import type { AppConfig, IndexReport, VaultInfo } from "../types";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  ErrorBanner,
  Loading,
  PageHeader,
} from "../components/ui";
import "./workspace.css";

type ReindexKind = "refresh" | "rebuild";

export default function Settings() {
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [vault, setVault] = useState<VaultInfo | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [reindexing, setReindexing] = useState<ReindexKind | null>(null);
  const [report, setReport] = useState<IndexReport | null>(null);
  const [reindexError, setReindexError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    Promise.all([api.appConfig(), api.vaultInfo()])
      .then(([appConfig, vaultInfo]) => {
        if (cancelled) return;
        setConfig(appConfig);
        setVault(vaultInfo);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function runReindex(kind: ReindexKind) {
    setReindexing(kind);
    setReindexError(null);
    setReport(null);
    try {
      setReport(await api.reindex(kind === "rebuild"));
    } catch (err) {
      setReindexError(String(err));
    } finally {
      setReindexing(null);
    }
  }

  return (
    <>
      <PageHeader
        title="Settings"
        subtitle="Vault, AI provider and index maintenance."
      />

      {loading ? <Loading label="Loading settings…" /> : null}
      {error ? <ErrorBanner message={error} /> : null}

      {!loading && !error && vault && config ? (
        <>
          <Card title="Vault">
            <dl className="kv">
              <dt>Vault directory</dt>
              <dd className="mono">{vault.vaultDir}</dd>
              <dt>Database</dt>
              <dd className="mono">{vault.databasePath}</dd>
              <dt>Schema version</dt>
              <dd>v{vault.schemaVersion}</dd>
              <dt>Memories</dt>
              <dd>
                {vault.stats.memories_active} active ·{" "}
                {vault.stats.memories_archived} archived ·{" "}
                {vault.stats.memories_total} total
              </dd>
              <dt>Documents</dt>
              <dd>{vault.stats.documents}</dd>
              <dt>Tags</dt>
              <dd>{vault.stats.tags}</dd>
              <dt>Audit entries</dt>
              <dd>{vault.stats.audit_entries}</dd>
            </dl>
          </Card>

          <Card title="AI provider">
            <dl className="kv">
              <dt>Model</dt>
              <dd>
                {config.aiConfigured ? (
                  <Badge tone="good">{config.aiModel ?? "default model"}</Badge>
                ) : (
                  <Badge tone="neutral">not configured</Badge>
                )}
              </dd>
              <dt>Status</dt>
              <dd className="muted">
                {config.aiConfigured
                  ? "AI features are available."
                  : "Set the provider environment variables to enable AI features."}
              </dd>
            </dl>
          </Card>

          <Card title="Index maintenance">
            <p className="muted">
              Refresh re-indexes changed memories. Rebuild drops and recreates
              the full index.
            </p>
            <div className="pill-row">
              <Button
                onClick={() => runReindex("refresh")}
                disabled={reindexing !== null}
              >
                {reindexing === "refresh" ? "Refreshing…" : "Refresh index"}
              </Button>
              <Button
                variant="ghost"
                onClick={() => runReindex("rebuild")}
                disabled={reindexing !== null}
              >
                {reindexing === "rebuild" ? "Rebuilding…" : "Rebuild index"}
              </Button>
            </div>
            {reindexError ? <ErrorBanner message={reindexError} /> : null}
            {report ? (
              <div className="pill-row" role="status">
                <Badge tone="good">
                  {report.memories_scanned} memories scanned
                </Badge>
                <Badge tone="info">{report.fts_updated} FTS updated</Badge>
                <Badge tone="neutral">
                  {report.embeddings_updated} embeddings updated
                </Badge>
              </div>
            ) : null}
          </Card>

          <Card title="API keys">
            <p className="muted">
              Provider API keys are read from the environment at startup. They
              are never displayed here and are not stored in the vault.
            </p>
          </Card>
        </>
      ) : null}

      {!loading && !error && !vault ? (
        <EmptyState
          title="No vault info"
          description="The backend returned no vault information."
        />
      ) : null}
    </>
  );
}

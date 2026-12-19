import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { AuditEntry, IndexReport, Stats } from "../types";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  ErrorBanner,
  Loading,
  PageHeader,
} from "../components/ui";
import { ConfirmButton } from "../components/ConfirmButton";
import { formatDate, shortId } from "../components/format";
import { useNavigate } from "../components/navigation";
import { StatCard } from "../components/StatCard";

const quickLinks = [
  { id: "memories", label: "Find memories", hint: "Filter, inspect and edit the memory store" },
  { id: "knowledge", label: "Browse documents", hint: "Source documents and their full content" },
  { id: "search", label: "Run a search", hint: "Hybrid retrieval with filters and reranking" },
  { id: "context", label: "Assemble context", hint: "Build a token-budgeted context package" },
] as const;

export default function Dashboard() {
  const navigate = useNavigate();
  const [stats, setStats] = useState<Stats | null>(null);
  const [audit, setAudit] = useState<AuditEntry[]>([]);
  const [statsError, setStatsError] = useState<string | null>(null);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [reindexing, setReindexing] = useState<"index" | "rebuild" | null>(null);
  const [indexReport, setIndexReport] = useState<IndexReport | null>(null);
  const [indexError, setIndexError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    const [statsResult, auditResult] = await Promise.allSettled([
      api.stats(),
      api.listAudit(12),
    ]);

    if (statsResult.status === "fulfilled") {
      setStats(statsResult.value);
      setStatsError(null);
    } else {
      setStatsError(String(statsResult.reason));
    }

    if (auditResult.status === "fulfilled") {
      setAudit(auditResult.value);
      setAuditError(null);
    } else {
      setAuditError(String(auditResult.reason));
    }

    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function runReindex(rebuild: boolean) {
    setReindexing(rebuild ? "rebuild" : "index");
    setIndexError(null);
    try {
      const report = await api.reindex(rebuild);
      setIndexReport(report);
      await load();
    } catch (error) {
      setIndexError(String(error));
    } finally {
      setReindexing(null);
    }
  }

  return (
    <>
      <PageHeader
        title="Dashboard"
        subtitle="System health, vault stats and recent activity."
        actions={
          <Button variant="ghost" onClick={() => void load()} disabled={loading}>
            {loading ? "Refreshing…" : "Refresh"}
          </Button>
        }
      />

      {statsError ? <ErrorBanner message={`Vault stats unavailable: ${statsError}`} /> : null}

      {loading && !stats ? (
        <Loading label="Reading vault stats…" />
      ) : stats ? (
        <div className="grid grid-auto">
          <StatCard label="Active memories" value={stats.memories_active} tone="good" />
          <StatCard label="Archived" value={stats.memories_archived} tone="warn" />
          <StatCard label="Documents" value={stats.documents} tone="info" />
          <StatCard label="Tags" value={stats.tags} />
          <StatCard label="Revisions" value={stats.revisions} />
          <StatCard label="Audit entries" value={stats.audit_entries} />
        </div>
      ) : null}

      <div className="grid grid-2">
        <Card
          title="Index status"
          actions={<Badge tone={indexReport ? "good" : "neutral"}>{indexReport ? "reindexed" : "ready"}</Badge>}
        >
          <p className="muted">
            Reindex refreshes full-text and embedding indexes from the vault. Rebuild regenerates
            them from scratch.
          </p>
          {indexError ? <ErrorBanner message={indexError} /> : null}
          {indexReport ? (
            <div className="grid grid-3">
              <StatCard label="Memories scanned" value={indexReport.memories_scanned} />
              <StatCard label="FTS updated" value={indexReport.fts_updated} />
              <StatCard label="Embeddings" value={indexReport.embeddings_updated} />
            </div>
          ) : (
            <p className="muted">No reindex run in this session.</p>
          )}
          <div className="row-actions">
            <Button onClick={() => void runReindex(false)} disabled={reindexing !== null}>
              {reindexing === "index" ? "Reindexing…" : "Reindex"}
            </Button>
            <ConfirmButton
              confirmLabel="Rebuild index"
              onConfirm={() => void runReindex(true)}
              disabled={reindexing !== null}
            >
              Rebuild
            </ConfirmButton>
          </div>
        </Card>

        <Card title="Quick actions">
          <div className="quick-links">
            {quickLinks.map((link) => (
              <button
                key={link.id}
                type="button"
                className="quick-link"
                onClick={() => navigate(link.id)}
              >
                <span className="quick-link-title">{link.label}</span>
                <span className="quick-link-hint">{link.hint}</span>
              </button>
            ))}
          </div>
        </Card>
      </div>

      <Card title="Recent activity" actions={<Badge>{audit.length}</Badge>}>
        {auditError ? (
          <ErrorBanner message={auditError} />
        ) : audit.length === 0 ? (
          <EmptyState
            title="No activity yet"
            description="Audit entries appear here as the vault changes."
          />
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>Time</th>
                  <th>Actor</th>
                  <th>Action</th>
                  <th>Entity</th>
                </tr>
              </thead>
              <tbody>
                {audit.map((entry) => (
                  <tr key={entry.id}>
                    <td className="muted">{formatDate(entry.at)}</td>
                    <td>{entry.actor}</td>
                    <td>
                      <Badge tone="info">{entry.action}</Badge>
                    </td>
                    <td className="mono">
                      {entry.entity_type}
                      {entry.entity_id ? ` · ${shortId(entry.entity_id)}` : ""}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Card>
    </>
  );
}

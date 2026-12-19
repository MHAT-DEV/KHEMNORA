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
import { shortId } from "../components/format";
import { useNavigate } from "../components/navigation";
import { StatCard } from "../components/StatCard";
import { useI18n } from "../i18n";

const quickLinks = [
  {
    id: "memories",
    title: "dashboard.quick.findMemories.title",
    hint: "dashboard.quick.findMemories.hint",
  },
  {
    id: "knowledge",
    title: "dashboard.quick.browseDocuments.title",
    hint: "dashboard.quick.browseDocuments.hint",
  },
  {
    id: "search",
    title: "dashboard.quick.runSearch.title",
    hint: "dashboard.quick.runSearch.hint",
  },
  {
    id: "context",
    title: "dashboard.quick.assembleContext.title",
    hint: "dashboard.quick.assembleContext.hint",
  },
] as const;

export default function Dashboard() {
  const { t, date } = useI18n();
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
        title={t("dashboard.title")}
        subtitle={t("dashboard.subtitle")}
        actions={
          <Button variant="ghost" onClick={() => void load()} disabled={loading}>
            {loading ? t("dashboard.refreshing") : t("dashboard.refresh")}
          </Button>
        }
      />

      {statsError ? (
        <ErrorBanner
          message={t("dashboard.statsUnavailable", { error: statsError })}
        />
      ) : null}

      {loading && !stats ? (
        <Loading label={t("dashboard.loadingStats")} />
      ) : stats ? (
        <div className="grid grid-auto">
          <StatCard
            label={t("dashboard.activeMemories")}
            value={stats.memories_active}
            tone="good"
          />
          <StatCard
            label={t("dashboard.archived")}
            value={stats.memories_archived}
            tone="warn"
          />
          <StatCard
            label={t("dashboard.documents")}
            value={stats.documents}
            tone="info"
          />
          <StatCard label={t("dashboard.tags")} value={stats.tags} />
          <StatCard label={t("dashboard.revisions")} value={stats.revisions} />
          <StatCard
            label={t("dashboard.auditEntries")}
            value={stats.audit_entries}
          />
        </div>
      ) : null}

      <div className="grid grid-2">
        <Card
          title={t("dashboard.index.title")}
          actions={
            <Badge tone={indexReport ? "good" : "neutral"}>
              {indexReport
                ? t("dashboard.index.reindexed")
                : t("dashboard.index.ready")}
            </Badge>
          }
        >
          <p className="muted">{t("dashboard.index.description")}</p>
          {indexError ? <ErrorBanner message={indexError} /> : null}
          {indexReport ? (
            <div className="grid grid-3">
              <StatCard
                label={t("dashboard.index.memoriesScanned")}
                value={indexReport.memories_scanned}
              />
              <StatCard
                label={t("dashboard.index.ftsUpdated")}
                value={indexReport.fts_updated}
              />
              <StatCard
                label={t("dashboard.index.embeddings")}
                value={indexReport.embeddings_updated}
              />
            </div>
          ) : (
            <p className="muted">{t("dashboard.index.noRun")}</p>
          )}
          <div className="row-actions">
            <Button
              onClick={() => void runReindex(false)}
              disabled={reindexing !== null}
            >
              {reindexing === "index"
                ? t("dashboard.index.reindexing")
                : t("dashboard.index.reindex")}
            </Button>
            <ConfirmButton
              confirmLabel={t("dashboard.index.rebuildConfirm")}
              onConfirm={() => void runReindex(true)}
              disabled={reindexing !== null}
            >
              {t("dashboard.index.rebuild")}
            </ConfirmButton>
          </div>
        </Card>

        <Card title={t("dashboard.quick.title")}>
          <div className="quick-links">
            {quickLinks.map((link) => (
              <button
                key={link.id}
                type="button"
                className="quick-link"
                onClick={() => navigate(link.id)}
              >
                <span className="quick-link-title">{t(link.title)}</span>
                <span className="quick-link-hint">{t(link.hint)}</span>
              </button>
            ))}
          </div>
        </Card>
      </div>

      <Card
        title={t("dashboard.recent.title")}
        actions={<Badge>{audit.length}</Badge>}
      >
        {auditError ? (
          <ErrorBanner message={auditError} />
        ) : audit.length === 0 ? (
          <EmptyState
            title={t("dashboard.recent.emptyTitle")}
            description={t("dashboard.recent.emptyDescription")}
          />
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t("dashboard.table.time")}</th>
                  <th>{t("dashboard.table.actor")}</th>
                  <th>{t("dashboard.table.action")}</th>
                  <th>{t("dashboard.table.entity")}</th>
                </tr>
              </thead>
              <tbody>
                {audit.map((entry) => (
                  <tr key={entry.id}>
                    <td className="muted">{date(entry.at)}</td>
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

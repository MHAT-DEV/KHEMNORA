import { Fragment, useEffect, useMemo, useState } from "react";
import { api } from "../api";
import { useEventVersion } from "../events";
import type { AuditEntry } from "../types";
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
import "./workspace.css";

const LIMITS = [25, 50, 100, 200];
const ALL = "all";

export default function AgentActivity() {
  const { t, dateTime } = useI18n();
  const [entries, setEntries] = useState<AuditEntry[]>([]);
  const [limit, setLimit] = useState(50);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [actor, setActor] = useState(ALL);
  const [action, setAction] = useState(ALL);
  const [expandedId, setExpandedId] = useState<number | null>(null);
  const version = useEventVersion({
    resources: ["vault", "memory", "document", "entity", "mcp", "cli"],
  });

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .listAudit(limit)
      .then((list) => {
        if (!cancelled) setEntries(list);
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
  }, [limit, version]);

  const actors = useMemo(
    () => Array.from(new Set(entries.map((entry) => entry.actor))).sort(),
    [entries],
  );
  const actions = useMemo(
    () => Array.from(new Set(entries.map((entry) => entry.action))).sort(),
    [entries],
  );

  const filtered = useMemo(
    () =>
      entries.filter(
        (entry) =>
          (actor === ALL || entry.actor === actor) &&
          (action === ALL || entry.action === action),
      ),
    [entries, actor, action],
  );

  return (
    <>
      <PageHeader
        title={t("activity.title")}
        subtitle={t("activity.subtitle")}
      />

      <Card>
        <div className="stat-strip">
          <div className="stat-chip">
            <span className="stat-value">{entries.length}</span>
            <span className="stat-label">{t("common.entries")}</span>
          </div>
          <div className="stat-chip">
            <span className="stat-value">{actors.length}</span>
            <span className="stat-label">{t("common.actors")}</span>
          </div>
          <div className="stat-chip">
            <span className="stat-value">{actions.length}</span>
            <span className="stat-label">{t("common.actions")}</span>
          </div>
          <div className="stat-chip">
            <span className="stat-value">{filtered.length}</span>
            <span className="stat-label">{t("common.matching")}</span>
          </div>
        </div>
        <div className="filter-row">
          <Field label={t("common.actor")}>
            <select
              value={actor}
              onChange={(event) => setActor(event.target.value)}
            >
              <option value={ALL}>{t("common.allActors")}</option>
              {actors.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("common.action")}>
            <select
              value={action}
              onChange={(event) => setAction(event.target.value)}
            >
              <option value={ALL}>{t("common.allActions")}</option>
              {actions.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t("common.limit")}>
            <select
              value={limit}
              onChange={(event) => setLimit(Number(event.target.value))}
              disabled={loading}
            >
              {LIMITS.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>
          </Field>
          <div className="pill-row push-right">
            <Button
              variant="ghost"
              disabled={actor === ALL && action === ALL}
              onClick={() => {
                setActor(ALL);
                setAction(ALL);
              }}
            >
              {t("common.clearFilters")}
            </Button>
          </div>
        </div>
      </Card>

      <Card
        title={t("activity.auditLog")}
        actions={
          <Badge tone="info">
            {t("common.rows", { count: filtered.length })}
          </Badge>
        }
      >
        {loading ? <Loading label={t("activity.loading")} /> : null}
        {error ? <ErrorBanner message={error} /> : null}
        {!loading && !error && filtered.length === 0 ? (
          <EmptyState
            title={t("activity.emptyTitle")}
            description={
              entries.length === 0
                ? t("activity.emptyVault")
                : t("activity.emptyFiltered")
            }
          />
        ) : null}
        {!loading && !error && filtered.length > 0 ? (
          <table className="table">
            <thead>
              <tr>
                <th>{t("common.time")}</th>
                <th>{t("common.actor")}</th>
                <th>{t("common.action")}</th>
                <th>{t("common.entity")}</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {filtered.map((entry) => (
                <Fragment key={entry.id}>
                  <tr>
                    <td className="muted">{dateTime(entry.at)}</td>
                    <td>
                      <Badge tone="info">{entry.actor}</Badge>
                    </td>
                    <td>{entry.action}</td>
                    <td>
                      {entry.entity_type}
                      {entry.entity_id ? (
                        <div className="mono-small">{entry.entity_id}</div>
                      ) : null}
                    </td>
                    <td>
                      <Button
                        variant="ghost"
                        onClick={() =>
                          setExpandedId(
                            expandedId === entry.id ? null : entry.id,
                          )
                        }
                      >
                        {expandedId === entry.id
                          ? t("common.hide")
                          : t("common.detail")}
                      </Button>
                    </td>
                  </tr>
                  {expandedId === entry.id ? (
                    <tr>
                      <td colSpan={5}>
                        <pre className="detail-pre">
                          {JSON.stringify(entry.detail ?? null, null, 2)}
                        </pre>
                      </td>
                    </tr>
                  ) : null}
                </Fragment>
              ))}
            </tbody>
          </table>
        ) : null}
      </Card>
    </>
  );
}

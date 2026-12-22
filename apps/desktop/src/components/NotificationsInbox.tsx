import { useState } from "react";
import { useI18n } from "../i18n";
import {
  useNotifications,
  type NotificationTab,
} from "../notifications";
import type {
  NotificationCategory,
  NotificationItem,
  NotificationSeverity,
} from "../types";
import { ConfirmDialog } from "./ConfirmDialog";
import { SidePanel } from "./SidePanel";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  Loading,
} from "./ui";

const TABS: NotificationTab[] = ["all", "unread", "important", "errors"];

const CATEGORIES: NotificationCategory[] = [
  "update",
  "model",
  "task",
  "agent",
  "vault",
  "system",
  "security",
];

function severityTone(
  severity: NotificationSeverity,
): "info" | "good" | "warn" | "bad" {
  switch (severity) {
    case "success":
      return "good";
    case "warning":
      return "warn";
    case "error":
    case "critical":
      return "bad";
    default:
      return "info";
  }
}

function NotificationRow({ item }: { item: NotificationItem }) {
  const { t, dateTime } = useI18n();
  const notifications = useNotifications();
  return (
    <li
      className={`notification-row severity-${item.severity}${
        item.readAt ? "" : " is-unread"
      }`}
    >
      <div className="notification-row-head">
        <span
          className={`notification-dot severity-${item.severity}`}
          aria-hidden="true"
        />
        <span className="notification-title">{item.title}</span>
        <span className="muted small">{dateTime(item.updatedAt)}</span>
      </div>
      <p className="notification-message">{item.message}</p>
      {item.progress ? (
        <div className="notification-progress">
          <div className="token-meter" aria-hidden="true">
            <div
              className="token-meter-fill"
              style={{
                width: item.progress.total
                  ? `${Math.min(
                      100,
                      Math.round(
                        (item.progress.current / item.progress.total) * 100,
                      ),
                    )}%`
                  : "100%",
              }}
            />
          </div>
          <span className="muted small">
            {item.progress.current}
            {item.progress.total !== null ? ` / ${item.progress.total}` : ""}{" "}
            {item.progress.unit}
          </span>
        </div>
      ) : null}
      <div className="notification-meta">
        <Badge tone={severityTone(item.severity)}>
          {t(`notificationSeverity.${item.severity}`)}
        </Badge>
        <Badge tone="neutral">{t(`notificationCategory.${item.category}`)}</Badge>
        {item.occurrences > 1 ? (
          <span className="muted small">×{item.occurrences}</span>
        ) : null}
        {item.resolvedAt ? (
          <Badge tone="good">{t("notifications.resolved")}</Badge>
        ) : null}
        {item.dismissedAt ? (
          <Badge tone="warn">{t("notifications.dismissed")}</Badge>
        ) : null}
      </div>
      <div className="row-actions">
        {item.target ? (
          <Button variant="ghost" onClick={() => notifications.navigateTo(item.target)}>
            {t("notifications.open")}
          </Button>
        ) : null}
        <Button
          variant="ghost"
          onClick={() => void notifications.markRead(item.id, !item.readAt)}
        >
          {item.readAt ? t("notifications.markUnread") : t("notifications.markRead")}
        </Button>
        <Button
          variant="ghost"
          onClick={() => void notifications.resolve(item.id, !item.resolvedAt)}
        >
          {item.resolvedAt ? t("notifications.reopen") : t("notifications.resolve")}
        </Button>
        {item.dismissedAt ? (
          <Button
            variant="ghost"
            onClick={() => void notifications.restore(item.id)}
          >
            {t("notifications.restore")}
          </Button>
        ) : (
          <Button
            variant="ghost"
            onClick={() => void notifications.dismiss(item.id)}
          >
            {t("notifications.dismiss")}
          </Button>
        )}
      </div>
    </li>
  );
}

/** Compact, non-modal inbox opened from the titlebar bell. */
export function NotificationsInbox() {
  const { t } = useI18n();
  const notifications = useNotifications();
  const [confirmClear, setConfirmClear] = useState(false);
  const emptyCopy: Record<NotificationTab, string> = {
    all: t("notifications.emptyAll"),
    unread: t("notifications.emptyUnread"),
    important: t("notifications.emptyImportant"),
    errors: t("notifications.emptyErrors"),
  };
  return (
    <>
      <SidePanel
        open={notifications.inboxOpen}
        onClose={notifications.closeInbox}
        title={t("notifications.title")}
        subtitle={t("notifications.subtitle", {
          unread: notifications.summary.unread,
        })}
        actions={
          <Button
            variant="ghost"
            onClick={() => void notifications.markAllRead()}
            disabled={notifications.summary.unread === 0}
          >
            {t("notifications.markAllRead")}
          </Button>
        }
        footer={
          <div className="row-actions spread">
            <span className="muted small">
              {t("notifications.activeCount", {
                count: notifications.summary.active,
              })}
            </span>
            <Button variant="ghost" onClick={() => setConfirmClear(true)}>
              {t("notifications.clearOld")}
            </Button>
          </div>
        }
      >
        <div className="notification-toolbar">
          <div
            className="segmented"
            role="tablist"
            aria-label={t("notifications.filters")}
          >
            {TABS.map((tab) => (
              <button
                key={tab}
                type="button"
                role="tab"
                aria-selected={notifications.filter.tab === tab}
                className={`segmented-item${
                  notifications.filter.tab === tab ? " active" : ""
                }`}
                onClick={() =>
                  notifications.setFilter({ ...notifications.filter, tab })
                }
              >
                {t(`notifications.tab.${tab}`)}
              </button>
            ))}
          </div>
          <select
            aria-label={t("notifications.category")}
            value={notifications.filter.category ?? ""}
            onChange={(event) =>
              notifications.setFilter({
                ...notifications.filter,
                category: (event.target.value || null) as NotificationCategory | null,
              })
            }
          >
            <option value="">{t("notifications.allCategories")}</option>
            {CATEGORIES.map((category) => (
              <option key={category} value={category}>
                {t(`notificationCategory.${category}`)}
              </option>
            ))}
          </select>
        </div>

        {notifications.error ? (
          <ErrorBanner message={notifications.error} />
        ) : null}

        {notifications.loading && notifications.visibleItems.length === 0 ? (
          <Loading label={t("notifications.loading")} />
        ) : notifications.visibleItems.length === 0 ? (
          <EmptyState
            title={t("notifications.emptyTitle")}
            description={emptyCopy[notifications.filter.tab]}
          />
        ) : (
          <>
            <ul className="notification-list">
              {notifications.visibleItems.map((item) => (
                <NotificationRow key={item.id} item={item} />
              ))}
            </ul>
            {notifications.hasMore ? (
              <div className="row-actions center">
                <Button
                  variant="ghost"
                  disabled={notifications.loading}
                  onClick={() => void notifications.loadMore()}
                >
                  {notifications.loading
                    ? t("notifications.loadingMore")
                    : t("notifications.loadMore")}
                </Button>
              </div>
            ) : null}
          </>
        )}
      </SidePanel>

      <ConfirmDialog
        open={confirmClear}
        title={t("notifications.clearTitle")}
        description={t("notifications.clearDescription")}
        confirmLabel={t("notifications.clearConfirm")}
        onCancel={() => setConfirmClear(false)}
        onConfirm={() => {
          setConfirmClear(false);
          void notifications.clearOld();
        }}
      />
    </>
  );
}

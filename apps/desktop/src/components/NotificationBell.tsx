import { useI18n } from "../i18n";
import { useNotifications } from "../notifications";
import { Tooltip } from "./Tooltip";

/**
 * Persistent entry point for the Notifications Hub. The badge mirrors the
 * durable unread count; the accessible name includes it because the badge
 * itself is decorative.
 */
export function NotificationBell() {
  const { t } = useI18n();
  const { summary, inboxOpen, openInbox, closeInbox } = useNotifications();
  const label =
    summary.unread > 0
      ? t("notifications.bellUnread", { count: summary.unread })
      : t("notifications.title");
  return (
    <Tooltip label={t("notifications.title")} placement="bottom-end">
      <button
        type="button"
        className={`titlebar-bell${inboxOpen ? " is-open" : ""}${
          summary.criticalUnread > 0 ? " has-critical" : ""
        }`}
        aria-label={label}
        aria-haspopup="dialog"
        aria-expanded={inboxOpen}
        onClick={() => (inboxOpen ? closeInbox() : openInbox())}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
          <path
            d="M8 1.5a4 4 0 0 0-4 4v2.2L2.6 10.3a.6.6 0 0 0 .5.9h9.8a.6.6 0 0 0 .5-.9L12 7.7V5.5a4 4 0 0 0-4-4Z"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.2"
            strokeLinejoin="round"
          />
          <path d="M6.4 13a1.7 1.7 0 0 0 3.2 0" fill="none" stroke="currentColor" strokeWidth="1.2" />
        </svg>
        {summary.unread > 0 ? (
          <span className="notification-badge" aria-hidden="true">
            {summary.unread > 99 ? "99+" : summary.unread}
          </span>
        ) : null}
      </button>
    </Tooltip>
  );
}

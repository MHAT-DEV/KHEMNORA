import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { api } from "./api";
import { useEventVersion } from "./events";
import { useToast, type ToastTone } from "./components/Toast";
import { useI18n } from "./i18n";
import type {
  NotificationCategory,
  NotificationItem,
  NotificationListArgs,
  NotificationSeverity,
  NotificationSummary,
} from "./types";
import { isTauri } from "./window";

export const NOTIFICATION_PREFS_KEY = "khemnora.notifications.prefs";
/** Toast cooldown for repeated updates of the same notification. */
export const TOAST_COOLDOWN_MS = 30_000;
/** Inbox page size; the backend caps one request at 200. */
export const NOTIFICATION_PAGE_SIZE = 50;

export interface NotificationPreferences {
  toasts: boolean;
  update: boolean;
  model: boolean;
  task: boolean;
  agent: boolean;
  vault: boolean;
  system: boolean;
  security: boolean;
}

export const DEFAULT_NOTIFICATION_PREFERENCES: NotificationPreferences = {
  toasts: true,
  update: true,
  model: true,
  task: true,
  agent: true,
  vault: true,
  system: true,
  security: true,
};

export function readNotificationPreferences(): NotificationPreferences {
  try {
    const raw = window.localStorage.getItem(NOTIFICATION_PREFS_KEY);
    if (!raw) return DEFAULT_NOTIFICATION_PREFERENCES;
    const parsed = JSON.parse(raw) as Partial<NotificationPreferences>;
    return { ...DEFAULT_NOTIFICATION_PREFERENCES, ...parsed };
  } catch {
    return DEFAULT_NOTIFICATION_PREFERENCES;
  }
}

export function writeNotificationPreferences(
  preferences: NotificationPreferences,
): void {
  try {
    window.localStorage.setItem(
      NOTIFICATION_PREFS_KEY,
      JSON.stringify(preferences),
    );
  } catch {
    // Applies for this session.
  }
}

export type NotificationTab = "all" | "unread" | "important" | "errors";

export interface NotificationFilterState {
  tab: NotificationTab;
  category: NotificationCategory | null;
}

export const DEFAULT_NOTIFICATION_FILTER: NotificationFilterState = {
  tab: "all",
  category: null,
};

const EMPTY_SUMMARY: NotificationSummary = {
  unread: 0,
  importantUnread: 0,
  criticalUnread: 0,
  active: 0,
};

/** Map a stored target's first segment to an existing app page. */
const TARGET_PAGES: Record<string, string> = {
  dashboard: "dashboard",
  home: "dashboard",
  knowledge: "knowledge",
  memories: "knowledge",
  memory: "knowledge",
  search: "search",
  graph: "graph",
  activity: "activity",
  cognitive: "cognitive",
  settings: "settings",
};

export function targetPage(target: string | null): string | null {
  if (!target) return null;
  const head = target.split(/[/:]/)[0];
  return TARGET_PAGES[head] ?? null;
}

export function severityTone(severity: NotificationSeverity): ToastTone {
  switch (severity) {
    case "success":
      return "success";
    case "warning":
      return "warning";
    case "error":
    case "critical":
      return "error";
    default:
      return "info";
  }
}

/**
 * Toast decision. Critical entries always interrupt; everything else obeys
 * the master switch and its category. Low-value repeats are suppressed:
 * grouped info entries toast only on their first occurrence and the same
 * entry has a cooldown.
 */
export function shouldToast(
  item: NotificationItem,
  preferences: NotificationPreferences,
  lastShownAt: Map<string, number>,
  now: number,
): boolean {
  if (item.dismissedAt || item.resolvedAt) return false;
  if (item.severity === "critical") return true;
  if (!preferences.toasts || !preferences[item.category]) return false;
  if (item.severity === "info" || item.severity === "success") {
    return item.occurrences === 1;
  }
  const last = lastShownAt.get(item.id) ?? 0;
  return now - last > TOAST_COOLDOWN_MS;
}

function filterArgs(
  filter: NotificationFilterState,
  offset = 0,
): NotificationListArgs {
  return {
    unreadOnly: filter.tab === "unread",
    importantOnly: filter.tab === "important" || filter.tab === "errors",
    category: filter.category,
    limit: NOTIFICATION_PAGE_SIZE,
    offset,
  };
}

export interface NotificationsContextValue {
  summary: NotificationSummary;
  items: NotificationItem[];
  /** Items after the client-side errors filter. */
  visibleItems: NotificationItem[];
  /** More rows exist beyond the loaded page(s). */
  hasMore: boolean;
  loadMore: () => Promise<void>;
  loading: boolean;
  error: string | null;
  filter: NotificationFilterState;
  setFilter: (filter: NotificationFilterState) => void;
  inboxOpen: boolean;
  openInbox: () => void;
  closeInbox: () => void;
  refresh: () => Promise<void>;
  markRead: (id: string, read: boolean) => Promise<void>;
  markAllRead: () => Promise<void>;
  dismiss: (id: string) => Promise<void>;
  restore: (id: string) => Promise<void>;
  resolve: (id: string, resolved: boolean) => Promise<void>;
  clearOld: () => Promise<void>;
  navigateTo: (target: string | null) => void;
  preferences: NotificationPreferences;
  setPreferences: (preferences: NotificationPreferences) => void;
}

const NotificationsContext = createContext<NotificationsContextValue | null>(
  null,
);

const fallback: NotificationsContextValue = {
  summary: EMPTY_SUMMARY,
  items: [],
  visibleItems: [],
  hasMore: false,
  loadMore: async () => {},
  loading: false,
  error: null,
  filter: DEFAULT_NOTIFICATION_FILTER,
  setFilter: () => {},
  inboxOpen: false,
  openInbox: () => {},
  closeInbox: () => {},
  refresh: async () => {},
  markRead: async () => {},
  markAllRead: async () => {},
  dismiss: async () => {},
  restore: async () => {},
  resolve: async () => {},
  clearOld: async () => {},
  navigateTo: () => {},
  preferences: DEFAULT_NOTIFICATION_PREFERENCES,
  setPreferences: () => {},
};

export function NotificationsProvider({
  children,
  onNavigate,
}: {
  children: ReactNode;
  onNavigate: (page: string) => void;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [summary, setSummary] = useState<NotificationSummary>(EMPTY_SUMMARY);
  const [items, setItems] = useState<NotificationItem[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [filter, setFilterState] = useState<NotificationFilterState>(
    DEFAULT_NOTIFICATION_FILTER,
  );
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [inboxOpen, setInboxOpen] = useState(false);
  const [preferences, setPreferencesState] = useState<NotificationPreferences>(
    readNotificationPreferences,
  );
  const version = useEventVersion({ resources: ["vault"] });

  const preferencesRef = useRef(preferences);
  preferencesRef.current = preferences;
  const filterRef = useRef(filter);
  filterRef.current = filter;
  const seenRef = useRef<Map<string, string>>(new Map());
  const toastAtRef = useRef<Map<string, number>>(new Map());
  const startedRef = useRef(false);
  const itemsRef = useRef<NotificationItem[]>([]);
  itemsRef.current = items;

  const navigateTo = useCallback(
    (target: string | null) => {
      const page = targetPage(target);
      if (page) onNavigate(page);
      setInboxOpen(false);
    },
    [onNavigate],
  );
  const navigateRef = useRef(navigateTo);
  navigateRef.current = navigateTo;

  const pull = useCallback(async () => {
    setLoading(true);
    try {
      const [nextSummary, nextItems] = await Promise.all([
        api.notificationsSummary(),
        api.notificationsList(filterArgs(filterRef.current)),
      ]);
      setSummary(nextSummary);
      setItems(nextItems);
      setHasMore(nextItems.length === NOTIFICATION_PAGE_SIZE);
      setError(null);
      const now = Date.now();
      for (const item of nextItems) {
        if (seenRef.current.get(item.id) === item.updatedAt) continue;
        seenRef.current.set(item.id, item.updatedAt);
        if (!startedRef.current) continue;
        if (!shouldToast(item, preferencesRef.current, toastAtRef.current, now)) {
          continue;
        }
        toastAtRef.current.set(item.id, now);
        toast.notify({
          tone: severityTone(item.severity),
          message: item.title,
          persist: item.severity === "critical",
          action: item.target
            ? {
                label: item.actions[0]?.label ?? t("notifications.open"),
                onClick: () => navigateRef.current(item.target),
              }
            : undefined,
        });
      }
      startedRef.current = true;
    } catch (loadError) {
      setError(String(loadError));
    } finally {
      setLoading(false);
    }
  }, [toast, t]);

  const loadMore = useCallback(async () => {
    setLoading(true);
    try {
      const next = await api.notificationsList(
        filterArgs(filterRef.current, itemsRef.current.length),
      );
      setHasMore(next.length === NOTIFICATION_PAGE_SIZE);
      // Merge by id: a grouped entry can appear on both pages with newer data.
      setItems((current) => {
        const byId = new Map(current.map((item) => [item.id, item]));
        for (const item of next) byId.set(item.id, item);
        return [...byId.values()];
      });
      setError(null);
    } catch (loadError) {
      setError(String(loadError));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void api.notificationsExpire().catch(() => {});
  }, []);

  useEffect(() => {
    void pull();
  }, [pull, version, filter]);

  // Same-process changes (updater, maintenance) arrive as a Tauri event.
  useEffect(() => {
    if (!isTauri()) return;
    let stop: (() => void) | undefined;
    let cancelled = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen("notifications:changed", () => {
          void pull();
        }),
      )
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      stop?.();
    };
  }, [pull]);

  const run = useCallback(
    async (operation: () => Promise<unknown>) => {
      try {
        await operation();
        await pull();
      } catch (actionError) {
        setError(String(actionError));
      }
    },
    [pull],
  );

  const markRead = useCallback(
    (id: string, read: boolean) => run(() => api.notificationsMarkRead(id, read)),
    [run],
  );
  const markAllRead = useCallback(
    () => run(() => api.notificationsMarkAllRead()),
    [run],
  );
  const dismiss = useCallback(
    (id: string) => run(() => api.notificationsDismiss(id)),
    [run],
  );
  const restore = useCallback(
    (id: string) => run(() => api.notificationsRestore(id)),
    [run],
  );
  const resolve = useCallback(
    (id: string, resolved: boolean) =>
      run(() => api.notificationsResolve(id, resolved)),
    [run],
  );
  const clearOld = useCallback(
    () => run(() => api.notificationsClear(30)),
    [run],
  );

  const setFilter = useCallback((next: NotificationFilterState) => {
    setFilterState(next);
    seenRef.current.clear();
  }, []);

  const setPreferences = useCallback((next: NotificationPreferences) => {
    setPreferencesState(next);
    writeNotificationPreferences(next);
  }, []);

  const visibleItems = useMemo(
    () =>
      filter.tab === "errors"
        ? items.filter(
            (item) => item.severity === "error" || item.severity === "critical",
          )
        : items,
    [items, filter.tab],
  );

  const value = useMemo<NotificationsContextValue>(
    () => ({
      summary,
      items,
      visibleItems,
      hasMore,
      loadMore,
      loading,
      error,
      filter,
      setFilter,
      inboxOpen,
      openInbox: () => setInboxOpen(true),
      closeInbox: () => setInboxOpen(false),
      refresh: pull,
      markRead,
      markAllRead,
      dismiss,
      restore,
      resolve,
      clearOld,
      navigateTo,
      preferences,
      setPreferences,
    }),
    [
      summary,
      items,
      visibleItems,
      hasMore,
      loadMore,
      loading,
      error,
      filter,
      setFilter,
      inboxOpen,
      pull,
      markRead,
      markAllRead,
      dismiss,
      restore,
      resolve,
      clearOld,
      navigateTo,
      preferences,
      setPreferences,
    ],
  );

  return (
    <NotificationsContext.Provider value={value}>
      {children}
    </NotificationsContext.Provider>
  );
}

export function useNotifications(): NotificationsContextValue {
  return useContext(NotificationsContext) ?? fallback;
}

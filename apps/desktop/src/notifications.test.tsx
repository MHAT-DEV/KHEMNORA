import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { NotificationBell } from "./components/NotificationBell";
import { NotificationsInbox } from "./components/NotificationsInbox";
import { ToastProvider } from "./components/Toast";
import { appEvents } from "./events";
import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  NotificationsProvider,
  readNotificationPreferences,
  shouldToast,
  targetPage,
  writeNotificationPreferences,
  NOTIFICATION_PREFS_KEY,
} from "./notifications";
import type { NotificationItem, NotificationSummary } from "./types";

const apiMock = vi.hoisted(() => ({
  notificationsExpire: vi.fn(),
  notificationsSummary: vi.fn(),
  notificationsList: vi.fn(),
  notificationsMarkRead: vi.fn(),
  notificationsMarkAllRead: vi.fn(),
  notificationsDismiss: vi.fn(),
  notificationsRestore: vi.fn(),
  notificationsResolve: vi.fn(),
  notificationsClear: vi.fn(),
}));

vi.mock("./api", () => ({ api: apiMock }));

const summary: NotificationSummary = {
  unread: 3,
  importantUnread: 1,
  criticalUnread: 0,
  active: 4,
};

function item(overrides: Partial<NotificationItem> = {}): NotificationItem {
  return {
    id: "n-1",
    category: "update",
    eventType: "update.available",
    severity: "info",
    title: "KHEMNORA 0.5.0 is available",
    message: "Version 0.5.0 can be downloaded.",
    source: "updater",
    relatedId: null,
    target: "settings/updates",
    actions: [{ id: "open-updates", label: "Open updates", target: "settings/updates" }],
    dedupKey: "update:0.5.0",
    progress: null,
    metadata: {},
    occurrences: 1,
    createdAt: "2026-12-22T00:00:00.000Z",
    updatedAt: "2026-12-22T00:00:00.000Z",
    readAt: null,
    dismissedAt: null,
    resolvedAt: null,
    expiresAt: null,
    ...overrides,
  };
}

function renderHub() {
  const onNavigate = vi.fn();
  const view = render(
    <ToastProvider>
      <NotificationsProvider onNavigate={onNavigate}>
        <NotificationBell />
        <NotificationsInbox />
      </NotificationsProvider>
    </ToastProvider>,
  );
  return { onNavigate, view };
}

describe("notifications", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    appEvents.reset();
    window.localStorage.clear();
    apiMock.notificationsExpire.mockResolvedValue(0);
    apiMock.notificationsSummary.mockResolvedValue(summary);
    apiMock.notificationsList.mockResolvedValue([item()]);
    apiMock.notificationsMarkRead.mockResolvedValue(item({ readAt: "2026-12-22T01:00:00.000Z" }));
    apiMock.notificationsMarkAllRead.mockResolvedValue(3);
    apiMock.notificationsDismiss.mockResolvedValue(
      item({ dismissedAt: "2026-12-22T01:00:00.000Z" }),
    );
    apiMock.notificationsResolve.mockResolvedValue(item());
    apiMock.notificationsRestore.mockResolvedValue(item());
    apiMock.notificationsClear.mockResolvedValue(0);
  });

  it("shows the unread badge and opens the inbox", async () => {
    renderHub();
    const bell = await screen.findByRole("button", {
      name: "Notifications, 3 unread",
    });
    expect(bell).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(bell);
    expect(bell).toHaveAttribute("aria-expanded", "true");
    expect(
      await screen.findByText("KHEMNORA 0.5.0 is available"),
    ).toBeInTheDocument();
    expect(screen.getByRole("dialog", { name: "Notifications" })).toBeInTheDocument();
  });

  it("marks read, resolves and dismisses through the api", async () => {
    renderHub();
    fireEvent.click(
      await screen.findByRole("button", { name: "Notifications, 3 unread" }),
    );

    fireEvent.click(await screen.findByRole("button", { name: "Mark read" }));
    await waitFor(() =>
      expect(apiMock.notificationsMarkRead).toHaveBeenCalledWith("n-1", true),
    );

    fireEvent.click(screen.getByRole("button", { name: "Resolve" }));
    await waitFor(() =>
      expect(apiMock.notificationsResolve).toHaveBeenCalledWith("n-1", true),
    );

    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    await waitFor(() =>
      expect(apiMock.notificationsDismiss).toHaveBeenCalledWith("n-1"),
    );

    fireEvent.click(screen.getByRole("button", { name: "Mark all read" }));
    await waitFor(() => expect(apiMock.notificationsMarkAllRead).toHaveBeenCalled());
  });

  it("navigates to a validated target and closes the inbox", async () => {
    const { onNavigate } = renderHub();
    fireEvent.click(
      await screen.findByRole("button", { name: "Notifications, 3 unread" }),
    );
    fireEvent.click(await screen.findByRole("button", { name: "Open" }));
    expect(onNavigate).toHaveBeenCalledWith("settings");
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "Notifications" })).toBeNull(),
    );
  });

  it("renders empty and error states", async () => {
    apiMock.notificationsList.mockResolvedValue([]);
    apiMock.notificationsSummary.mockResolvedValue({
      unread: 0,
      importantUnread: 0,
      criticalUnread: 0,
      active: 0,
    });
    const { view } = renderHub();
    fireEvent.click(await screen.findByRole("button", { name: "Notifications" }));
    expect(await screen.findByText("Nothing here")).toBeInTheDocument();

    apiMock.notificationsSummary.mockRejectedValue("vault is locked");
    act(() => {
      appEvents.emit({
        type: "vault.changed",
        origin: "sync",
        resource: "vault",
        sequence: 5,
        digest: "X",
      });
    });
    expect(await screen.findByText("vault is locked")).toBeInTheDocument();
    view.unmount();
  });

  it("toasts a new critical event but not a grouped info repeat", async () => {
    apiMock.notificationsList.mockResolvedValue([]);
    apiMock.notificationsSummary.mockResolvedValue({
      unread: 0,
      importantUnread: 0,
      criticalUnread: 0,
      active: 0,
    });
    renderHub();
    await waitFor(() => expect(apiMock.notificationsList).toHaveBeenCalled());

    apiMock.notificationsList.mockResolvedValue([
      item({
        id: "critical-1",
        severity: "critical",
        category: "security",
        title: "Permission violation",
        occurrences: 1,
      }),
      item({
        id: "grouped-1",
        severity: "info",
        title: "Model progress",
        occurrences: 4,
      }),
    ]);
    act(() => {
      appEvents.emit({
        type: "vault.changed",
        origin: "sync",
        resource: "vault",
        sequence: 6,
        digest: "Y",
      });
    });

    expect(await screen.findByText("Permission violation")).toBeInTheDocument();
    expect(screen.queryByText("Model progress")).toBeNull();
  });

  it("maps only known targets and applies the toast policy", () => {
    expect(targetPage("settings/updates")).toBe("settings");
    expect(targetPage("memory/mem-1")).toBe("knowledge");
    expect(targetPage("https://example.com")).toBeNull();
    expect(targetPage(null)).toBeNull();

    const now = 10_000_000;
    const shown = new Map<string, number>();
    expect(
      shouldToast(
        item({ severity: "critical", category: "system" }),
        { ...DEFAULT_NOTIFICATION_PREFERENCES, toasts: false },
        shown,
        now,
      ),
      "critical bypasses the switches",
    ).toBe(true);
    expect(
      shouldToast(
        item({ severity: "info" }),
        { ...DEFAULT_NOTIFICATION_PREFERENCES, update: false },
        shown,
        now,
      ),
    ).toBe(false);
    expect(
      shouldToast(
        item({ severity: "info", occurrences: 3 }),
        DEFAULT_NOTIFICATION_PREFERENCES,
        shown,
        now,
      ),
    ).toBe(false);
    expect(
      shouldToast(
        item({ severity: "warning", id: "warn-1" }),
        DEFAULT_NOTIFICATION_PREFERENCES,
        shown,
        now,
      ),
    ).toBe(true);
    shown.set("warn-1", now);
    expect(
      shouldToast(
        item({ severity: "warning", id: "warn-1" }),
        DEFAULT_NOTIFICATION_PREFERENCES,
        shown,
        now + 1_000,
      ),
      "repeats respect the cooldown",
    ).toBe(false);
  });

  it("loads the next page and keeps existing entries", async () => {
    const firstPage = Array.from({ length: 50 }, (_, index) =>
      item({ id: `n-${index}`, title: `Notification ${index}` }),
    );
    apiMock.notificationsList.mockResolvedValueOnce(firstPage);
    renderHub();
    fireEvent.click(
      await screen.findByRole("button", { name: /Notifications/ }),
    );

    fireEvent.click(await screen.findByRole("button", { name: "Load more" }));
    expect(apiMock.notificationsList).toHaveBeenLastCalledWith(
      expect.objectContaining({ offset: 50 }),
    );
  });

  it("recovers from invalid stored preferences", () => {
    window.localStorage.setItem(NOTIFICATION_PREFS_KEY, "{broken");
    expect(readNotificationPreferences()).toEqual(DEFAULT_NOTIFICATION_PREFERENCES);
    window.localStorage.setItem(
      NOTIFICATION_PREFS_KEY,
      JSON.stringify({ toasts: false, unknown: true }),
    );
    expect(readNotificationPreferences()).toMatchObject({
      toasts: false,
      update: true,
    });
  });

  it("persists notification preferences", () => {
    writeNotificationPreferences({
      ...DEFAULT_NOTIFICATION_PREFERENCES,
      toasts: false,
      task: false,
    });
    expect(JSON.parse(window.localStorage.getItem(NOTIFICATION_PREFS_KEY) ?? "{}")).toMatchObject({
      toasts: false,
      task: false,
    });
    expect(readNotificationPreferences()).toMatchObject({ toasts: false, task: false });
  });
});

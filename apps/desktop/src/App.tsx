import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import iconUrl from "./assets/khemnora-icon.svg";
import { NavigationProvider } from "./components/navigation";
import { NotificationBell } from "./components/NotificationBell";
import { NotificationsInbox } from "./components/NotificationsInbox";
import { RestartGuard } from "./components/RestartGuard";
import { Titlebar } from "./components/Titlebar";
import { ToastProvider } from "./components/Toast";
import { VaultOnboarding } from "./components/VaultOnboarding";
import { VaultRecovery } from "./components/VaultRecovery";
import { VaultSync } from "./components/VaultSync";
import { appEvents, useEventVersion } from "./events";
import { LanguageProvider, useI18n } from "./i18n";
import { MotionProvider } from "./motion";
import { NotificationsProvider } from "./notifications";
import { ThemeProvider, useTheme } from "./theme";
import { UpdateProvider, useUpdates } from "./updates";
import type { ComponentReport, VaultInfo, VaultLifecycleStatus } from "./types";
import ActivityHub from "./pages/ActivityHub";
import CognitiveHub from "./pages/CognitiveHub";
import Dashboard from "./pages/Dashboard";
import GraphViewer from "./pages/GraphViewer";
import KnowledgeHub from "./pages/KnowledgeHub";
import KnowledgeEnginePage from "./pages/KnowledgeEngine";
import SearchHub from "./pages/SearchHub";
import Settings from "./pages/Settings";

// Navigation contract: every entry is a default-exported component in
// src/pages/<Name>.tsx. Add pages here; do not rename existing ones.
const navigation = [
  {
    id: "dashboard",
    labelKey: "nav.home",
    icon: "◈",
    page: Dashboard,
    group: "nav.group.workspace",
  },
  {
    id: "knowledge",
    labelKey: "nav.knowledge",
    icon: "▤",
    page: KnowledgeHub,
    group: "nav.group.workspace",
  },
  {
    id: "search",
    labelKey: "nav.search",
    icon: "⌕",
    page: SearchHub,
    group: "nav.group.workspace",
  },
  {
    id: "engine",
    labelKey: "nav.knowledgeEngine",
    icon: "?",
    page: KnowledgeEnginePage,
    group: "nav.group.workspace",
  },
  {
    id: "graph",
    labelKey: "nav.connections",
    icon: "⬡",
    page: GraphViewer,
    group: "nav.group.workspace",
  },
  {
    id: "activity",
    labelKey: "nav.activity",
    icon: "◎",
    page: ActivityHub,
    group: "nav.group.workspace",
  },
  {
    id: "cognitive",
    labelKey: "nav.cognitive",
    icon: "◉",
    page: CognitiveHub,
    group: "nav.group.workspace",
  },
  {
    id: "settings",
    labelKey: "nav.settings",
    icon: "⚙",
    page: Settings,
    group: "nav.group.system",
  },
] as const;

function vaultName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

const SIDEBAR_STORAGE_KEY = "khemnora.sidebar";
const PAGE_STORAGE_KEY = "khemnora.page";

function storedCompact(): boolean {
  try {
    return window.localStorage.getItem(SIDEBAR_STORAGE_KEY) === "compact";
  } catch {
    return false;
  }
}

/** Reopen on the last page, but never on a page this build no longer has. */
function storedPage(): string {
  try {
    const value = window.localStorage.getItem(PAGE_STORAGE_KEY);
    if (value && navigation.some((item) => item.id === value)) return value;
  } catch {
    // Storage can be unavailable; the default page still works.
  }
  return "dashboard";
}

export default function App() {
  return (
    <ThemeProvider>
      <LanguageProvider>
        <MotionProvider>
          <UpdateProvider>
            <ToastProvider>
              <AppShell />
            </ToastProvider>
          </UpdateProvider>
        </MotionProvider>
      </LanguageProvider>
    </ThemeProvider>
  );
}

function AppShell() {
  const { t } = useI18n();
  const { available } = useUpdates();
  const { resolved } = useTheme();
  const [activeId, setActiveId] = useState<string>(storedPage);
  const [vault, setVault] = useState<VaultInfo | null>(null);
  const [vaultError, setVaultError] = useState<string | null>(null);
  const [vaultLoading, setVaultLoading] = useState(true);
  const [lifecycle, setLifecycle] = useState<VaultLifecycleStatus | null>(null);
  const [components, setComponents] = useState<ComponentReport | null>(null);
  const [componentsLoading, setComponentsLoading] = useState(false);
  const [componentsError, setComponentsError] = useState<string | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [compact, setCompact] = useState(storedCompact);

  useEffect(() => {
    try {
      window.localStorage.setItem(PAGE_STORAGE_KEY, activeId);
    } catch {
      // The page still works for this session.
    }
  }, [activeId]);

  function toggleCompact() {
    setCompact((current) => {
      const next = !current;
      try {
        window.localStorage.setItem(
          SIDEBAR_STORAGE_KEY,
          next ? "compact" : "expanded",
        );
      } catch {
        // The choice still applies for this session.
      }
      return next;
    });
  }

  // Any durable change (local or from another process) refreshes the counts
  // in the sidebar without reopening the vault.
  const version = useEventVersion({
    resources: ["vault", "memory", "document", "entity", "index", "mcp"],
  });

  const loadVault = useCallback(async () => {
    setVaultLoading(true);
    setVaultError(null);
    try {
      // The lifecycle report comes from files on disk. It distinguishes a
      // first launch from a locked, legacy-plaintext or interrupted vault
      // before anything is opened or created.
      const status = await api.vaultStatus();
      setLifecycle(status);
      if (status.active) {
        setVault(await api.vaultInfo());
      } else {
        setVault(null);
      }
    } catch (loadError) {
      setVault(null);
      setVaultError(String(loadError));
    } finally {
      setVaultLoading(false);
    }
  }, []);

  const loadComponents = useCallback(async (refresh = false) => {
    setComponentsLoading(true);
    setComponentsError(null);
    try {
      setComponents(await api.runtimeComponents(refresh));
    } catch (loadError) {
      setComponentsError(String(loadError));
    } finally {
      setComponentsLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadVault();
  }, [loadVault]);

  useEffect(() => {
    if (vault) {
      void loadComponents();
    }
  }, [vault, loadComponents]);

  const booting =
    (vaultLoading && !vault && !vaultError) ||
    Boolean(vault && componentsLoading && !components && !componentsError);
  const vaultFailed = !vault && vaultError !== null;
  // Never flash the setup screen while an active vault is still being loaded.
  const onboarding =
    !vault && !vaultError && lifecycle !== null && !lifecycle.active && !vaultLoading;

  const handleVaultOpened = useCallback((info: VaultInfo) => {
    setVault(info);
    setVaultError(null);
    void api
      .vaultStatus()
      .then((status) => setLifecycle(status))
      .catch(() => {
        // The next event-driven refresh retries; the opened vault stays usable.
      });
  }, []);

  // A long model load or a slow disk should not look like a frozen window.
  const [bootSeconds, setBootSeconds] = useState(0);
  useEffect(() => {
    if (!booting) {
      setBootSeconds(0);
      return;
    }
    const started = Date.now();
    const timer = window.setInterval(() => {
      setBootSeconds(Math.floor((Date.now() - started) / 1000));
    }, 1_000);
    return () => window.clearInterval(timer);
  }, [booting]);

  useEffect(() => {
    appEvents.setVault(vault?.vaultDir);
  }, [vault?.vaultDir]);

  useEffect(() => {
    if (version === 0) return;
    let cancelled = false;
    api
      .vaultInfo()
      .then((info) => {
        if (!cancelled) {
          setVault(info);
          setVaultError(null);
        }
      })
      .catch(() => {
        // The revision watcher reports reachability; keep the last counts.
      });
    return () => {
      cancelled = true;
    };
  }, [version]);

  // Keep the native window chrome in step with the webview theme.
  useEffect(() => {
    void api.setWindowTheme?.(resolved)?.catch(() => {});
  }, [resolved]);

  const active = navigation.find((item) => item.id === activeId) ?? navigation[0];
  const ActivePage = active.page;
  const navigationValue = useMemo(
    () => ({ activeId, navigate: setActiveId }),
    [activeId],
  );

  return (
    <NavigationProvider value={navigationValue}>
      <NotificationsProvider
        onNavigate={(page) => {
          if (navigation.some((item) => item.id === page)) setActiveId(page);
        }}
      >
      <a className="skip-link" href="#main-content">
        {t("nav.skipToContent")}
      </a>
      <div className="app-frame">
        <Titlebar
          context={t(active.labelKey)}
          statusSlot={
            <>
              {vault ? <VaultSync /> : null}
              <NotificationBell />
            </>
          }
          onOpenSearch={() => setActiveId("search")}
          onMenu={() => setMenuOpen(true)}
          menuOpen={menuOpen}
        />
        <RestartGuard />
        {vaultFailed ? (
          <VaultRecovery
            error={vaultError ?? ""}
            retrying={vaultLoading}
            onRetry={() => void loadVault()}
          />
        ) : onboarding ? (
          <VaultOnboarding
            status={lifecycle}
            onOpened={handleVaultOpened}
            onRefresh={() => void loadVault()}
          />
        ) : (
        <div className={`app-shell${compact ? " compact" : ""}`}>
        {booting ? (
          <div className="splash" role="status" aria-live="polite">
            <img className="splash-logo" src={iconUrl} alt="" />
            <div className="splash-name">KHEMNORA</div>
            <div className="splash-sub">{t("app.brandSub")}</div>
            <ol className="splash-steps">
              <li
                className={
                  vault ? "done" : vaultError ? "error" : "running"
                }
              >
                {t("shell.stepVault")}
              </li>
              <li
                className={
                  components
                    ? "done"
                    : componentsError
                      ? "error"
                      : vault
                        ? "running"
                        : "pending"
                }
              >
                {t("shell.stepComponents")}
              </li>
            </ol>
            <div className="splash-status">
              {vaultLoading
                ? t("shell.openingVault")
                : t("shell.checkingComponents")}
            </div>
            {bootSeconds >= 3 ? (
              <div className="splash-status">
                {t("shell.startingSeconds", { seconds: bootSeconds })}
              </div>
            ) : null}
          </div>
        ) : null}
        <aside className={`sidebar${menuOpen ? " open" : ""}`}>
          <div className="brand">
            <div className="brand-mark">
              <img className="brand-logo" src={iconUrl} alt="" />
            </div>
            <div className="brand-text">
              <div className="brand-name">KHEMNORA</div>
              <div className="brand-sub">{t("app.brandSub")}</div>
            </div>
            <button
              type="button"
              className="sidebar-collapse"
              aria-label={compact ? t("nav.expand") : t("nav.collapse")}
              aria-expanded={!compact}
              title={compact ? t("nav.expand") : t("nav.collapse")}
              onClick={toggleCompact}
            >
              {compact ? "»" : "«"}
            </button>
          </div>

          <nav className="nav" aria-label={t("nav.primary")}>
            {navigation.map((item, index) => (
              <div className="nav-group" key={item.id}>
                {index === 0 || navigation[index - 1].group !== item.group ? (
                  <div className="nav-group-label" aria-hidden="true">
                    {t(item.group)}
                  </div>
                ) : null}
                <button
                  type="button"
                  className={`nav-item${item.id === activeId ? " active" : ""}`}
                  aria-current={item.id === activeId ? "page" : undefined}
                  title={compact ? t(item.labelKey) : undefined}
                  onClick={() => {
                    setActiveId(item.id);
                    setMenuOpen(false);
                  }}
                >
                  <span className="nav-icon" aria-hidden="true">
                    {item.icon}
                  </span>
                  <span className="nav-label">{t(item.labelKey)}</span>
                </button>
              </div>
            ))}
          </nav>

          {available ? (
            <button
              type="button"
              className="update-strip"
              onClick={() => {
                setActiveId("settings");
                setMenuOpen(false);
              }}
            >
              <span className="status-dot ok" aria-hidden="true" />
              <span>
                {t("settings.updates.availableShort", {
                  version: available.version,
                })}
              </span>
            </button>
          ) : null}

          <div
            className={`vault-strip${vault ? " is-ready" : vaultError ? " is-error" : ""}`}
            aria-live="polite"
          >
            <span
              className={`status-dot ${vault ? "ok" : vaultError ? "bad" : "pending"}`}
              aria-hidden="true"
            />
            <div className="vault-strip-body">
              {vault ? (
                <>
                  <span className="vault-name" title={vault.vaultDir}>
                    {vaultName(vault.vaultDir)}
                  </span>
                  <span className="vault-meta">
                    {t("shell.memoriesDocs", {
                      memories: vault.stats.memories_active,
                      documents: vault.stats.documents,
                    })}
                  </span>
                </>
              ) : vaultError ? (
                <>
                  <span className="vault-name">{t("shell.vaultUnavailable")}</span>
                  <span className="vault-error" title={vaultError}>
                    {vaultError}
                  </span>
                  <button
                    type="button"
                    className="vault-retry"
                    onClick={() => void loadVault()}
                    disabled={vaultLoading}
                  >
                    {vaultLoading ? t("shell.retrying") : t("shell.retry")}
                  </button>
                </>
              ) : (
                <span className="vault-meta">{t("shell.openingVault")}</span>
              )}
            </div>
          </div>
        </aside>

        {menuOpen ? (
          <button
            type="button"
            className="sidebar-scrim"
            aria-label={t("shell.closeNavigation")}
            onClick={() => setMenuOpen(false)}
          />
        ) : null}

        <main className="main" id="main-content" tabIndex={-1}>
          <div className="page" key={active.id}>
            <ActivePage />
          </div>
        </main>
        </div>
        )}
        <NotificationsInbox />
      </div>
      </NotificationsProvider>
    </NavigationProvider>
  );
}

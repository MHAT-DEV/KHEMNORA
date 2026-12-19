import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import iconUrl from "./assets/khemnora-icon.svg";
import { NavigationProvider } from "./components/navigation";
import { LanguageProvider, useI18n } from "./i18n";
import { ThemeProvider, useTheme } from "./theme";
import { UpdateProvider, useUpdates } from "./updates";
import type { VaultInfo } from "./types";
import AgentActivity from "./pages/AgentActivity";
import ContextBuilder from "./pages/ContextBuilder";
import Dashboard from "./pages/Dashboard";
import GraphViewer from "./pages/GraphViewer";
import KnowledgeBrowser from "./pages/KnowledgeBrowser";
import MemoryExplorer from "./pages/MemoryExplorer";
import ProjectWorkspace from "./pages/ProjectWorkspace";
import SearchExplorer from "./pages/SearchExplorer";
import Settings from "./pages/Settings";
import Timeline from "./pages/Timeline";

// Navigation contract: every page is a default-exported component in
// src/pages/<Name>.tsx. Add pages here; do not rename existing ones.

const navigation = [
  { id: "dashboard", labelKey: "nav.dashboard", icon: "◈", page: Dashboard },
  { id: "memories", labelKey: "nav.memories", icon: "◇", page: MemoryExplorer },
  { id: "knowledge", labelKey: "nav.knowledge", icon: "▤", page: KnowledgeBrowser },
  { id: "search", labelKey: "nav.search", icon: "⌕", page: SearchExplorer },
  { id: "graph", labelKey: "nav.graph", icon: "⬡", page: GraphViewer },
  { id: "timeline", labelKey: "nav.timeline", icon: "⏱", page: Timeline },
  { id: "context", labelKey: "nav.context", icon: "✧", page: ContextBuilder },
  { id: "projects", labelKey: "nav.projects", icon: "▦", page: ProjectWorkspace },
  { id: "activity", labelKey: "nav.activity", icon: "◎", page: AgentActivity },
  { id: "settings", labelKey: "nav.settings", icon: "⚙", page: Settings },
] as const;

function vaultName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

export default function App() {
  return (
    <ThemeProvider>
      <LanguageProvider>
        <UpdateProvider>
          <AppShell />
        </UpdateProvider>
      </LanguageProvider>
    </ThemeProvider>
  );
}

function AppShell() {
  const { t } = useI18n();
  const { available } = useUpdates();
  const { resolved } = useTheme();
  const [activeId, setActiveId] = useState<string>("dashboard");
  const [vault, setVault] = useState<VaultInfo | null>(null);
  const [vaultError, setVaultError] = useState<string | null>(null);
  const [vaultLoading, setVaultLoading] = useState(true);
  const [menuOpen, setMenuOpen] = useState(false);

  const loadVault = useCallback(async () => {
    setVaultLoading(true);
    setVaultError(null);
    try {
      setVault(await api.openVault());
    } catch (openError) {
      // open_vault may fail when no vault is configured; fall back to the
      // currently opened vault before showing an error state.
      try {
        setVault(await api.vaultInfo());
      } catch {
        setVault(null);
        setVaultError(String(openError));
      }
    } finally {
      setVaultLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadVault();
  }, [loadVault]);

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
      <div className="app-shell">
        {vaultLoading && !vault && !vaultError ? (
          <div className="splash" role="status" aria-live="polite">
            <img className="splash-logo" src={iconUrl} alt="" />
            <div className="splash-name">KHEMNORA</div>
            <div className="splash-sub">{t("app.brandSub")}</div>
            <div className="splash-status">{t("shell.openingVault")}</div>
          </div>
        ) : null}
        <aside className={`sidebar${menuOpen ? " open" : ""}`}>
          <div className="brand">
            <div className="brand-mark">
              <img className="brand-logo" src={iconUrl} alt="" />
            </div>
            <div>
              <div className="brand-name">KHEMNORA</div>
              <div className="brand-sub">{t("app.brandSub")}</div>
            </div>
          </div>

          <nav className="nav" aria-label={t("nav.primary")}>
            {navigation.map((item) => (
              <button
                key={item.id}
                type="button"
                className={`nav-item${item.id === activeId ? " active" : ""}`}
                aria-current={item.id === activeId ? "page" : undefined}
                onClick={() => {
                  setActiveId(item.id);
                  setMenuOpen(false);
                }}
              >
                <span className="nav-icon" aria-hidden="true">
                  {item.icon}
                </span>
                {t(item.labelKey)}
              </button>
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

        <main className="main">
          <header className="topbar">
            <button
              type="button"
              className="icon-button menu-toggle"
              aria-label={t("shell.openNavigation")}
              aria-expanded={menuOpen}
              onClick={() => setMenuOpen(true)}
            >
              ☰
            </button>
            <div className="topbar-title">{t(active.labelKey)}</div>
            <div className="topbar-meta">
              {vault ? (
                <>
                  <span className="topbar-path mono" title={vault.vaultDir}>
                    {vault.vaultDir}
                  </span>
                  <span className="badge badge-neutral">
                    {t("shell.schema", { version: vault.schemaVersion })}
                  </span>
                </>
              ) : vaultError ? (
                <span className="badge badge-bad">{t("shell.vaultOffline")}</span>
              ) : (
                <span className="badge badge-neutral">{t("shell.connecting")}</span>
              )}
            </div>
          </header>
          <div className="page" key={active.id}>
            <ActivePage />
          </div>
        </main>
      </div>
    </NavigationProvider>
  );
}

import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import { NavigationProvider } from "./components/navigation";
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
  { id: "dashboard", label: "Dashboard", icon: "◈", page: Dashboard },
  { id: "memories", label: "Memory Explorer", icon: "◇", page: MemoryExplorer },
  { id: "knowledge", label: "Knowledge", icon: "▤", page: KnowledgeBrowser },
  { id: "search", label: "Search", icon: "⌕", page: SearchExplorer },
  { id: "graph", label: "Graph", icon: "⬡", page: GraphViewer },
  { id: "timeline", label: "Timeline", icon: "⏱", page: Timeline },
  { id: "context", label: "Context Builder", icon: "✧", page: ContextBuilder },
  { id: "projects", label: "Projects", icon: "▦", page: ProjectWorkspace },
  { id: "activity", label: "Agent Activity", icon: "◎", page: AgentActivity },
  { id: "settings", label: "Settings", icon: "⚙", page: Settings },
] as const;

function vaultName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

export default function App() {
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

  const active = navigation.find((item) => item.id === activeId) ?? navigation[0];
  const ActivePage = active.page;
  const navigationValue = useMemo(
    () => ({ activeId, navigate: setActiveId }),
    [activeId],
  );

  return (
    <NavigationProvider value={navigationValue}>
      <div className="app-shell">
        <aside className={`sidebar${menuOpen ? " open" : ""}`}>
          <div className="brand">
            <div className="brand-mark">◆</div>
            <div>
              <div className="brand-name">KHEMNORA</div>
              <div className="brand-sub">Memory &amp; Knowledge OS</div>
            </div>
          </div>

          <nav className="nav" aria-label="Primary">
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
                {item.label}
              </button>
            ))}
          </nav>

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
                    {vault.stats.memories_active} memories · {vault.stats.documents} docs
                  </span>
                </>
              ) : vaultError ? (
                <>
                  <span className="vault-name">Vault unavailable</span>
                  <span className="vault-error" title={vaultError}>
                    {vaultError}
                  </span>
                  <button
                    type="button"
                    className="vault-retry"
                    onClick={() => void loadVault()}
                    disabled={vaultLoading}
                  >
                    {vaultLoading ? "Retrying…" : "Retry"}
                  </button>
                </>
              ) : (
                <span className="vault-meta">Opening vault…</span>
              )}
            </div>
          </div>
        </aside>

        {menuOpen ? (
          <button
            type="button"
            className="sidebar-scrim"
            aria-label="Close navigation"
            onClick={() => setMenuOpen(false)}
          />
        ) : null}

        <main className="main">
          <header className="topbar">
            <button
              type="button"
              className="icon-button menu-toggle"
              aria-label="Open navigation"
              aria-expanded={menuOpen}
              onClick={() => setMenuOpen(true)}
            >
              ☰
            </button>
            <div className="topbar-title">{active.label}</div>
            <div className="topbar-meta">
              {vault ? (
                <>
                  <span className="topbar-path mono" title={vault.vaultDir}>
                    {vault.vaultDir}
                  </span>
                  <span className="badge badge-neutral">schema v{vault.schemaVersion}</span>
                </>
              ) : vaultError ? (
                <span className="badge badge-bad">vault offline</span>
              ) : (
                <span className="badge badge-neutral">connecting…</span>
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

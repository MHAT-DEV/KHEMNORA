import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import iconUrl from "../assets/khemnora-icon.svg";
import type {
  AppConfig,
  ComponentReport,
  DownloadProgress,
  EmbeddingInfo,
  IndexReport,
  MigrationStatus,
  SystemDiagnostics,
  UpdateChannel,
  VaultInfo,
} from "../types";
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
import { useI18n, type LanguageSetting, type MessageKey } from "../i18n";
import { useMotion, type MotionPreference } from "../motion";
import { useTheme, type ThemeMode } from "../theme";
import { pendingWork, restartRequest } from "../window";
import { useUpdates } from "../updates";
import { useNotifications } from "../notifications";
import { ModelRecommendations } from "../components/ModelRecommendations";
import { GenerationPanel } from "../components/GenerationPanel";
import { LocalModelBrowser } from "../components/LocalModelBrowser";
import { ModelCapabilityPanel } from "../components/ModelCapabilityPanel";
import { RetrievalBenchmarkPanel } from "../components/RetrievalBenchmarkPanel";
import Integrations, { HealthPanel } from "./Integrations";
import "./workspace.css";

type ReindexKind = "refresh" | "rebuild";

type SettingsTab =
  | "general"
  | "appearance"
  | "notifications"
  | "models"
  | "retrieval"
  | "storage"
  | "security"
  | "backup"
  | "updates"
  | "connections"
  | "advanced";

interface SettingsTabGroup {
  label: MessageKey;
  tabs: SettingsTab[];
}

export const SETTINGS_TAB_GROUPS: SettingsTabGroup[] = [
  {
    label: "settings.group.application",
    tabs: ["general", "appearance", "notifications"],
  },
  {
    label: "settings.group.ai",
    tabs: ["models", "retrieval"],
  },
  {
    label: "settings.group.vault",
    tabs: ["storage", "security", "backup"],
  },
  {
    label: "settings.group.system",
    tabs: ["updates", "connections", "advanced"],
  },
];

const SETTINGS_TABS: SettingsTab[] = SETTINGS_TAB_GROUPS.flatMap(
  (group) => group.tabs,
);
export { SETTINGS_TABS };

const THEMES: ThemeMode[] = ["light", "dark", "system"];
const MOTIONS: MotionPreference[] = ["system", "full", "reduced"];
// Categories with their own toast switch; critical events bypass them.
const CATEGORY_PREFERENCES = [
  "update",
  "model",
  "task",
  "agent",
  "vault",
  "system",
  "security",
] as const;
const LANGUAGES: LanguageSetting[] = [
  "en",
  "th",
  "ja",
  "ko",
  "zh-CN",
  "es",
  "de",
  "fr",
  "system",
];
const THEME_LABELS: Record<ThemeMode, MessageKey> = {
  light: "settings.appearance.light",
  dark: "settings.appearance.dark",
  system: "settings.appearance.system",
};
const THEME_HINTS: Record<ThemeMode, MessageKey> = {
  light: "settings.appearance.lightHint",
  dark: "settings.appearance.darkHint",
  system: "settings.appearance.systemHint",
};
const LANGUAGE_LABELS: Record<LanguageSetting, MessageKey> = {
  en: "settings.language.en",
  th: "settings.language.th",
  ja: "settings.language.ja",
  ko: "settings.language.ko",
  "zh-CN": "settings.language.zh-CN",
  es: "settings.language.es",
  de: "settings.language.de",
  fr: "settings.language.fr",
  system: "settings.language.system",
};

export default function Settings() {
  const { t, language, setting: languageSetting, setLanguage, date, dateTime } =
    useI18n();
  const { mode, setMode } = useTheme();
  const { preference: motionPreference, setPreference: setMotionPreference } =
    useMotion();
  const {
    channel,
    setChannel,
    autoCheck,
    setAutoCheck,
    available,
    checking,
    error: updateError,
    lastChecked,
    result: updateResult,
    check,
  } = useUpdates();
  const {
    preferences: notificationPreferences,
    setPreferences: setNotificationPreferences,
  } = useNotifications();

  const [tab, setTab] = useState<SettingsTab>("general");
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [vault, setVault] = useState<VaultInfo | null>(null);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [reindexing, setReindexing] = useState<ReindexKind | null>(null);
  const [report, setReport] = useState<IndexReport | null>(null);
  const [reindexError, setReindexError] = useState<string | null>(null);

  const [embedding, setEmbedding] = useState<EmbeddingInfo | null>(null);
  const [modelPath, setModelPath] = useState("");
  const [modelDialogOpen, setModelDialogOpen] = useState(false);
  const [configuringModel, setConfiguringModel] = useState(false);
  const [embeddingError, setEmbeddingError] = useState<string | null>(null);
  const [embeddingNotice, setEmbeddingNotice] = useState<string | null>(null);
  const [generationRefreshKey, setGenerationRefreshKey] = useState(0);

  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<DownloadProgress | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);
  const [installed, setInstalled] = useState(false);

  const [diagnostics, setDiagnostics] = useState<SystemDiagnostics | null>(null);
  const [diagnosticsError, setDiagnosticsError] = useState<string | null>(null);
  const [components, setComponents] = useState<ComponentReport | null>(null);
  const [componentsLoading, setComponentsLoading] = useState(false);
  const [componentsError, setComponentsError] = useState<string | null>(null);
  const [migration, setMigration] = useState<MigrationStatus | null>(null);

  async function checkComponents(refresh: boolean) {
    setComponentsLoading(true);
    setComponentsError(null);
    try {
      const [report, migrations] = await Promise.all([
        api.runtimeComponents(refresh),
        api.migrationStatus(),
      ]);
      setComponents(report);
      setMigration(migrations);
    } catch (checkError) {
      setComponentsError(String(checkError));
    } finally {
      setComponentsLoading(false);
    }
  }

  useEffect(() => {
    void checkComponents(false);
  }, []);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    Promise.all([api.appConfig(), api.vaultInfo(), api.appVersion()])
      .then(([appConfig, vaultInfo, version]) => {
        if (cancelled) return;
        setConfig(appConfig);
        setVault(vaultInfo);
        setAppVersion(version);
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
  }, []);

  // The embedding status can load a local model on first call, so it is
  // fetched once for the page rather than polled.
  useEffect(() => {
    let cancelled = false;
    api
      .embeddingInfo()
      .then((info) => {
        if (!cancelled) setEmbedding(info);
      })
      .catch((err: unknown) => {
        if (!cancelled) setEmbeddingError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Backup files are only read when the backup section is opened.
  useEffect(() => {
    if (tab !== "backup") return;
    let cancelled = false;
    setDiagnosticsError(null);
    api
      .systemDiagnostics()
      .then((result) => {
        if (!cancelled) setDiagnostics(result);
      })
      .catch((err: unknown) => {
        if (!cancelled) setDiagnosticsError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [tab]);

  useEffect(() => {
    if (!installing) return;
    // Progress events only exist inside the Tauri webview.
    if (!("__TAURI_INTERNALS__" in window)) return;
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void listen<DownloadProgress>("update://progress", (event) => {
      if (!cancelled) setProgress(event.payload);
    })
      .then((stop) => {
        if (cancelled) stop();
        else unlisten = stop;
      })
      .catch(() => {
        // Progress is best-effort; the install result still reports failure.
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [installing]);

  async function runReindex(kind: ReindexKind) {
    setReindexing(kind);
    setReindexError(null);
    setReport(null);
    try {
      setReport(await api.reindex(kind === "rebuild"));
      setEmbedding(await api.embeddingInfo());
    } catch (err) {
      setReindexError(String(err));
    } finally {
      setReindexing(null);
    }
  }

  function handleEmbeddingConfigured(nextReport: IndexReport) {
    setReport(nextReport);
    setEmbeddingNotice(null);
    setEmbeddingError(null);
    void api
      .embeddingInfo()
      .then((info) => setEmbedding(info))
      .catch((infoError) => setEmbeddingError(String(infoError)));
  }

  async function configureModel() {
    const path = modelPath.trim();
    if (!path) return;
    setConfiguringModel(true);
    setEmbeddingError(null);
    setEmbeddingNotice(null);
    try {
      setReport(await api.embeddingConfigure(path));
      setEmbedding(await api.embeddingInfo());
      setEmbeddingNotice(t("settings.embedding.installed"));
      setModelPath("");
    } catch (err) {
      setEmbeddingError(String(err));
    } finally {
      setConfiguringModel(false);
    }
  }

  async function installUpdate() {
    if (!available?.manifestUrl) return;
    setInstalling(true);
    setInstallError(null);
    setProgress(null);
    setInstalled(false);
    try {
      await pendingWork.run("update install", () =>
        api.installUpdate(available.manifestUrl!, available.version),
      );
      setInstalled(true);
    } catch (err) {
      setInstallError(String(err));
    } finally {
      setInstalling(false);
    }
  }

  const themeLabel = (value: ThemeMode) => t(THEME_LABELS[value]);
  const themeHint = (value: ThemeMode) => t(THEME_HINTS[value]);
  const languageLabel = (value: LanguageSetting) => t(LANGUAGE_LABELS[value]);

  const percent =
    progress && progress.total
      ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
      : null;

  return (
    <>
      <PageHeader title={t("settings.title")} subtitle={t("settings.subtitle")} />

      {loading ? <Loading label={t("common.loading")} /> : null}
      {error ? <ErrorBanner message={error} /> : null}

      {!loading && !error && vault && config ? (
        <>
          <div className="settings-layout">
            <nav
              className="settings-nav"
              role="tablist"
              aria-orientation="vertical"
              aria-label={t("settings.title")}
              onKeyDown={(event) => {
                const keys = ["ArrowDown", "ArrowRight", "ArrowUp", "ArrowLeft", "Home", "End"];
                if (!keys.includes(event.key)) return;
                const tabs = Array.from(
                  event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]'),
                );
                const current = tabs.indexOf(document.activeElement as HTMLButtonElement);
                if (current < 0 || tabs.length === 0) return;
                event.preventDefault();
                let next = current;
                if (event.key === "ArrowDown" || event.key === "ArrowRight") {
                  next = (current + 1) % tabs.length;
                } else if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
                  next = (current - 1 + tabs.length) % tabs.length;
                } else if (event.key === "Home") {
                  next = 0;
                } else if (event.key === "End") {
                  next = tabs.length - 1;
                }
                tabs[next].focus();
                tabs[next].click();
              }}
            >
              {SETTINGS_TAB_GROUPS.map((group) => (
                <div className="settings-nav-group" key={group.label}>
                  <p className="settings-nav-label">{t(group.label)}</p>
                  {group.tabs.map((id) => (
                    <button
                      key={id}
                      id={`settings-tab-${id}`}
                      type="button"
                      role="tab"
                      aria-selected={tab === id}
                      aria-controls="settings-tabpanel"
                      tabIndex={tab === id ? 0 : -1}
                      className={`settings-nav-item${tab === id ? " active" : ""}`}
                      onClick={() => setTab(id)}
                    >
                      {t(`settings.tab.${id}`)}
                    </button>
                  ))}
                </div>
              ))}
            </nav>

            <div
              id="settings-tabpanel"
              className="stack settings-panel"
              role="tabpanel"
              aria-labelledby={`settings-tab-${tab}`}
            >
              <p className="muted small auto-save-note">
                {t("settings.autoSave")}
              </p>
            {tab === "general" ? (
              <>
                <Card title={t("settings.about.title")}>
                  <div className="about">
                    <img className="about-logo" src={iconUrl} alt="" />
                    <div>
                      <div className="about-name">KHEMNORA</div>
                      <div className="muted">{t("app.brandSub")}</div>
                      <div className="muted small">
                        v{appVersion ?? "0.4.6"} · MIT
                      </div>
                      <p className="muted small">
                        {t("settings.about.description")}
                      </p>
                    </div>
                  </div>
                </Card>

                <Card title={t("settings.ai.title")}>
                  <dl className="kv">
                    <dt>{t("settings.ai.model")}</dt>
                    <dd>
                      {config.aiConfigured ? (
                        <Badge tone="good">
                          {config.aiModel ?? t("settings.ai.defaultModel")}
                        </Badge>
                      ) : (
                        <Badge tone="neutral">
                          {t("settings.ai.notConfigured")}
                        </Badge>
                      )}
                    </dd>
                    <dt>{t("settings.ai.status")}</dt>
                    <dd className="muted">
                      {config.aiConfigured
                        ? t("settings.ai.available")
                        : t("settings.ai.unavailable")}
                    </dd>
                  </dl>
                </Card>

                <ModelCapabilityPanel />

                <Card title={t("settings.apiKeys.title")}>
                  <p className="muted">{t("settings.apiKeys.description")}</p>
                </Card>
              </>
            ) : null}

            {tab === "appearance" ? (
              <>
                <Card title={t("settings.appearance.title")}>
                  <p className="muted">{t("settings.appearance.description")}</p>
                  <div
                    className="segmented"
                    role="group"
                    aria-label={t("settings.appearance.title")}
                  >
                    {THEMES.map((value) => (
                      <button
                        key={value}
                        type="button"
                        className={`segmented-item${mode === value ? " active" : ""}`}
                        aria-pressed={mode === value}
                        onClick={() => setMode(value)}
                      >
                        {themeLabel(value)}
                      </button>
                    ))}
                  </div>
                  <p className="muted small">{themeHint(mode)}</p>
                </Card>

                <Card title={t("settings.motion.title")}>
                  <p className="muted">{t("settings.motion.description")}</p>
                  <div
                    className="segmented"
                    role="group"
                    aria-label={t("settings.motion.title")}
                  >
                    {MOTIONS.map((value) => (
                      <button
                        key={value}
                        type="button"
                        className={`segmented-item${
                          motionPreference === value ? " active" : ""
                        }`}
                        aria-pressed={motionPreference === value}
                        onClick={() => setMotionPreference(value)}
                      >
                        {t(`settings.motion.${value}`)}
                      </button>
                    ))}
                  </div>
                  <p className="muted small">
                    {t(`settings.motion.${motionPreference}Hint`)}
                  </p>
                </Card>

                <Card title={t("settings.language.title")}>
                  <p className="muted">{t("settings.language.description")}</p>
                  <Field label={t("settings.language.title")}>
                    <select
                      value={languageSetting}
                      onChange={(event) =>
                        setLanguage(event.target.value as LanguageSetting)
                      }
                    >
                      {LANGUAGES.map((value) => (
                        <option key={value} value={value}>
                          {languageLabel(value)}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <p className="muted small">
                    {t("settings.language.current", {
                      language: languageLabel(language),
                    })}
                  </p>
                </Card>
              </>
            ) : null}

            {tab === "notifications" ? (
              <>
      <Card title={t("settings.notifications.title")}>
        <p className="muted">{t("settings.notifications.description")}</p>
        <label className="check">
          <input
            type="checkbox"
            checked={notificationPreferences.toasts}
            onChange={(event) =>
              setNotificationPreferences({
                ...notificationPreferences,
                toasts: event.target.checked,
              })
            }
          />
          {t("settings.notifications.toasts")}
        </label>
        <p className="muted small">
          {t("settings.notifications.toastsHint")}
        </p>
        <div className="check-grid" role="group" aria-label={t("settings.notifications.categories")}>
          {CATEGORY_PREFERENCES.map((category) => (
            <label className="check" key={category}>
              <input
                type="checkbox"
                checked={notificationPreferences[category]}
                onChange={(event) =>
                  setNotificationPreferences({
                    ...notificationPreferences,
                    [category]: event.target.checked,
                  })
                }
              />
              {t(`notificationCategory.${category}`)}
            </label>
          ))}
        </div>
        <p className="muted small">
          {t("settings.notifications.inboxHint")}
        </p>
      </Card>
              </>
            ) : null}

            {tab === "models" ? (
              <>
                <Card title={t("settings.embedding.title")}>
                  <p className="muted">{t("settings.embedding.description")}</p>
                  {embedding ? (
                    <>
                      <dl className="kv">
                        <dt>{t("settings.embedding.provider")}</dt>
                        <dd>
                          <Badge
                            tone={
                              embedding.status.provider === "neural" ? "good" : "neutral"
                            }
                          >
                            {embedding.status.provider === "neural"
                              ? t("settings.embedding.neural")
                              : t("settings.embedding.hashing")}
                          </Badge>
                        </dd>
                        <dt>{t("settings.embedding.model")}</dt>
                        <dd className="mono">{embedding.status.model}</dd>
                        <dt>{t("settings.embedding.dimensions")}</dt>
                        <dd>{embedding.status.dimensions}</dd>
                        <dt>{t("settings.embedding.vectors")}</dt>
                        <dd>
                          {t("settings.embedding.vectorsValue", {
                            embedded: embedding.status.embedded,
                            pending: embedding.status.pending,
                          })}
                        </dd>
                      </dl>
                      {embedding.capability ? (
                        <div className="stack-tight">
                          <p className="muted small">
                            <Badge
                              tone={
                                embedding.capability.compatible === true
                                  ? "good"
                                  : embedding.capability.compatible === false
                                    ? "bad"
                                    : "neutral"
                              }
                            >
                              {t("settings.embedding.capability")}
                            </Badge>{" "}
                            {embedding.capability.detail}
                          </p>
                          <p className="muted small">
                            {embedding.capability.nextStep}
                          </p>
                          {embedding.capability.multilingual ? (
                            <Badge tone="neutral">
                              {t("settings.embedding.multilingual")}
                            </Badge>
                          ) : null}
                          <p className="muted small">
                            {t("settings.embedding.prefixes", {
                              query: embedding.capability.queryPrefix || "none",
                              document:
                                embedding.capability.documentPrefix || "none",
                            })}
                          </p>
                        </div>
                      ) : null}
                      {embedding.fallback ? (
                        <p className="muted small">{embedding.fallback}</p>
                      ) : null}
                      {embedding.status.model_changed ? (
                        <Badge tone="warn">{t("settings.embedding.changed")}</Badge>
                      ) : null}
                      <div className="pill-row">
                        <Button
                          variant="ghost"
                          onClick={() => setModelDialogOpen(true)}
                        >
                          {t("models.find")}
                        </Button>
                      </div>
                      <details className="advanced-disclosure">
                        <summary>{t("settings.embedding.manualPath")}</summary>
                        <Field label={t("settings.embedding.pathLabel")}>
                          <input
                            value={modelPath}
                            onChange={(event) => setModelPath(event.target.value)}
                            placeholder={t("settings.embedding.pathPlaceholder")}
                            spellCheck={false}
                          />
                        </Field>
                        <div className="pill-row">
                          <Button
                            onClick={configureModel}
                            disabled={!modelPath.trim() || configuringModel}
                          >
                            {configuringModel
                              ? t("settings.embedding.installing")
                              : t("settings.embedding.install")}
                          </Button>
                        </div>
                      </details>
                    </>
                  ) : (
                    <Loading />
                  )}
                  {embeddingError ? <ErrorBanner message={embeddingError} /> : null}
                  {embeddingNotice ? (
                    <p className="muted small" role="status">
                      {embeddingNotice}
                    </p>
                  ) : null}
                  <p className="muted small">{t("settings.embedding.hint")}</p>
                </Card>

                <LocalModelBrowser
                  onEmbeddingConfigured={handleEmbeddingConfigured}
                  onGenerationSelected={() => setGenerationRefreshKey((value) => value + 1)}
                />

                <GenerationPanel key={generationRefreshKey} />
              </>
            ) : null}

            {tab === "retrieval" ? (
              <>
                <Card title={t("settings.index.title")}>
                  <p className="muted">{t("settings.index.description")}</p>
                  <div className="pill-row">
                    <Button
                      onClick={() => runReindex("refresh")}
                      disabled={reindexing !== null}
                    >
                      {reindexing === "refresh"
                        ? t("settings.index.refreshing")
                        : t("settings.index.refresh")}
                    </Button>
                    <Button
                      variant="ghost"
                      onClick={() => runReindex("rebuild")}
                      disabled={reindexing !== null}
                    >
                      {reindexing === "rebuild"
                        ? t("settings.index.rebuilding")
                        : t("settings.index.rebuild")}
                    </Button>
                  </div>
                  {reindexError ? <ErrorBanner message={reindexError} /> : null}
                  {report ? (
                    <div className="pill-row" role="status">
                      <Badge tone="good">
                        {t("settings.index.scanned", { count: report.memories_scanned })}
                      </Badge>
                      <Badge tone="info">
                        {t("settings.index.fts", { count: report.fts_updated })}
                      </Badge>
                      <Badge tone="neutral">
                        {t("settings.index.embeddings", {
                          count: report.embeddings_updated,
                        })}
                      </Badge>
                    </div>
                  ) : null}
                </Card>

                <RetrievalBenchmarkPanel />
              </>
            ) : null}

            {tab === "storage" ? (
              <>
                <Card title={t("settings.vault.title")}>
                  <dl className="kv">
                    <dt>{t("settings.vault.directory")}</dt>
                    <dd className="mono">{vault.vaultDir}</dd>
                    <dt>{t("settings.vault.database")}</dt>
                    <dd className="mono">{vault.databasePath}</dd>
                    <dt>{t("settings.vault.schema")}</dt>
                    <dd>v{vault.schemaVersion}</dd>
                    <dt>{t("settings.vault.memories")}</dt>
                    <dd>
                      {t("settings.vault.memoriesValue", {
                        active: vault.stats.memories_active,
                        archived: vault.stats.memories_archived,
                        total: vault.stats.memories_total,
                      })}
                    </dd>
                    <dt>{t("settings.vault.documents")}</dt>
                    <dd>{vault.stats.documents}</dd>
                    <dt>{t("settings.vault.tags")}</dt>
                    <dd>{vault.stats.tags}</dd>
                    <dt>{t("settings.vault.auditEntries")}</dt>
                    <dd>{vault.stats.audit_entries}</dd>
                  </dl>
                </Card>

                <Card title={t("settings.runtime.title")}>
                  <p className="muted">{t("settings.runtime.description")}</p>
                  <div className="pill-row">
                    {components ? (
                      <Badge tone={components.overall === "blocked" ? "bad" : undefined}>
                        {t("settings.runtime.overall")}: {components.overall}
                      </Badge>
                    ) : null}
                    {components?.cached ? (
                      <Badge>{t("settings.runtime.cached")}</Badge>
                    ) : null}
                    <Button
                      variant="ghost"
                      disabled={componentsLoading}
                      onClick={() => void checkComponents(true)}
                    >
                      {componentsLoading
                        ? t("settings.runtime.checking")
                        : t("settings.runtime.refresh")}
                    </Button>
                    {components?.components.some(
                      (component) =>
                        component.id === "search_index" &&
                        component.status === "missing",
                    ) ? (
                      <Button
                        disabled={reindexing !== null}
                        onClick={() => runReindex("refresh")}
                      >
                        {t("settings.runtime.repairIndex")}
                      </Button>
                    ) : null}
                  </div>
                  {componentsError ? (
                    <>
                      <ErrorBanner message={componentsError} />
                      <Button
                        variant="ghost"
                        onClick={() => void checkComponents(true)}
                      >
                        {t("settings.runtime.retry")}
                      </Button>
                    </>
                  ) : null}
                  {componentsLoading && !components ? (
                    <Loading label={t("settings.runtime.checking")} />
                  ) : null}
                  {components ? (
                    <ul className="list">
                      {components.components.map((component) => (
                        <li className="list-item" key={component.id}>
                          <div className="pill-row">
                            <Badge
                              tone={
                                component.status === "ready"
                                  ? "good"
                                  : component.status === "error" ||
                                      component.status === "missing"
                                    ? "bad"
                                    : undefined
                              }
                            >
                              {component.status}
                            </Badge>
                            <strong>{component.name}</strong>
                            {component.required ? null : (
                              <span className="muted small">
                                {t("settings.runtime.optional")}
                              </span>
                            )}
                          </div>
                          <div className="muted small">{component.detail}</div>
                          {component.action ? (
                            <div className="mono small">{component.action}</div>
                          ) : null}
                        </li>
                      ))}
                    </ul>
                  ) : null}
                  {migration ? (
                    <p className="muted small">
                      {t("settings.runtime.migration", {
                        current: migration.current_version,
                        latest: migration.latest_version,
                        pending: migration.pending.length,
                      })}
                      {migration.database_is_newer
                        ? ` · ${t("settings.runtime.newer")}`
                        : ""}
                      {migration.history_gap
                        ? ` · ${t("settings.runtime.gap")}`
                        : ""}
                    </p>
                  ) : null}
                </Card>
              </>
            ) : null}

            {tab === "security" ? (
              <>
                <Card title={t("settings.tab.security")}>
                  <p className="muted">{t("settings.security.description")}</p>
                  <dl className="kv">
                    <dt>{t("settings.security.encrypted")}</dt>
                    <dd>
                      <Badge tone={vault.encrypted ? "good" : "warn"}>
                        {vault.encrypted
                          ? t("settings.security.encryptedYes")
                          : t("settings.security.encryptedNo")}
                      </Badge>
                    </dd>
                  </dl>
                  <p className="muted small">{t("settings.security.hint")}</p>
                  <pre className="detail-pre">
                    khem vault encrypt --yes{"\n"}khem vault rotate
                  </pre>
                </Card>
                <Card title={t("settings.apiKeys.title")}>
                  <p className="muted">{t("settings.apiKeys.description")}</p>
                  <dl className="kv">
                    <dt>{t("settings.ai.model")}</dt>
                    <dd>
                      {config.aiConfigured ? (
                        <Badge tone="good">
                          {config.aiModel ?? t("settings.ai.defaultModel")}
                        </Badge>
                      ) : (
                        <Badge tone="neutral">
                          {t("settings.ai.notConfigured")}
                        </Badge>
                      )}
                    </dd>
                  </dl>
                </Card>
              </>
            ) : null}

            {tab === "backup" ? (
              <>
                <Card title={t("settings.tab.backup")}>
                  <p className="muted">{t("settings.backup.description")}</p>
                  {diagnosticsError ? (
                    <ErrorBanner message={diagnosticsError} />
                  ) : null}
                  <h3 className="section-title">{t("settings.backup.list")}</h3>
                  {!diagnostics && !diagnosticsError ? (
                    <Loading label={t("common.loading")} />
                  ) : diagnostics?.vault && diagnostics.vault.backups.length > 0 ? (
                    <ul className="entity-list">
                      {diagnostics.vault.backups.map((backup) => (
                        <li key={backup.name} className="entity-item">
                          <span className="mono-small">{backup.name}</span>
                          <Badge tone="neutral">
                            {t("settings.backup.size", {
                              size: Math.round(backup.size_bytes / 1024),
                            })}
                          </Badge>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="muted">{t("settings.backup.none")}</p>
                  )}
                  <p className="muted small">{t("settings.backup.hint")}</p>
                  <pre className="detail-pre">
                    khem backup --to D:\backups\khemnora.db{"\n"}
                    khem restore --from D:\backups\khemnora.db --yes
                  </pre>
                </Card>
                <Card title={t("settings.updates.recoveryTitle")}>
                  <p className="muted">{t("settings.updates.recoveryDescription")}</p>
                </Card>
              </>
            ) : null}

            {tab === "updates" ? (
              <Card title={t("settings.updates.title")}>
                <p className="muted">{t("settings.updates.description")}</p>
                <dl className="kv">
                  <dt>{t("settings.updates.currentVersion")}</dt>
                  <dd>
                    <Badge tone="neutral">v{appVersion ?? "0.4.6"}</Badge>
                  </dd>
                </dl>
                <div className="filter-row">
                  <Field label={t("settings.updates.channel")}>
                    <select
                      value={channel}
                      onChange={(event) =>
                        setChannel(event.target.value as UpdateChannel)
                      }
                      disabled={checking || installing}
                    >
                      <option value="stable">
                        {t("settings.updates.channelStable")}
                      </option>
                      <option value="beta">
                        {t("settings.updates.channelBeta")}
                      </option>
                    </select>
                  </Field>
                  <label className="check">
                    <input
                      type="checkbox"
                      checked={autoCheck}
                      onChange={(event) => setAutoCheck(event.target.checked)}
                    />
                    {t("settings.updates.autoCheck")}
                  </label>
                  <div className="pill-row push-right">
                    <Button
                      variant="ghost"
                      onClick={() => void api.openReleasesPage()}
                    >
                      {t("settings.updates.releaseLink")}
                    </Button>
                    <Button
                      variant="ghost"
                      onClick={() => void check(true)}
                      disabled={checking || installing}
                    >
                      {checking
                        ? t("settings.updates.checking")
                        : updateError
                          ? t("settings.updates.retry")
                          : t("settings.updates.check")}
                    </Button>
                  </div>
                </div>
                <p className="muted small">
                  {channel === "beta"
                    ? t("settings.updates.channelBetaHint")
                    : t("settings.updates.channelStableHint")}
                  {updateResult
                    ? ` · ${t("settings.updates.lastSuccessful", {
                        date: dateTime(
                          new Date(updateResult.checkedAt * 1000).toISOString(),
                        ),
                      })}`
                    : lastChecked
                      ? ` · ${t("settings.updates.lastChecked", {
                          date: date(new Date(lastChecked).toISOString()),
                        })}`
                      : ""}
                  {updateResult?.latestVersion
                    ? ` · ${t("settings.updates.latestVersion", {
                        version: updateResult.latestVersion,
                      })}`
                    : ""}
                </p>

                {updateResult?.cached ? (
                  <div className="inline-warning" role="status">
                    <strong>{t("settings.updates.cachedTitle")}</strong>
                    <span>
                      {t("settings.updates.cachedDescription", {
                        date: dateTime(
                          new Date(updateResult.checkedAt * 1000).toISOString(),
                        ),
                      })}
                    </span>
                    {updateResult.stale ? (
                      <span>{t("settings.updates.cachedStale")}</span>
                    ) : null}
                    <details>
                      <summary>{t("settings.updates.diagnostics")}</summary>
                      <pre className="mono small">
                        {updateResult.diagnostic ??
                          updateResult.warning ??
                          t("settings.updates.noDiagnostics")}
                      </pre>
                    </details>
                  </div>
                ) : null}

                {updateError && !updateResult?.cached ? (
                  <ErrorBanner
                    message={t("settings.updates.error", { error: updateError })}
                  />
                ) : null}

                {available ? (
                  <div className="update-card">
                    <div className="pill-row">
                      <h3>{available.name}</h3>
                      <Badge tone="info">v{available.version}</Badge>
                      {available.prerelease ? (
                        <Badge tone="warn">
                          {t("settings.updates.prerelease")}
                        </Badge>
                      ) : null}
                      {available.publishedAt ? (
                        <span className="muted small">
                          {t("settings.updates.published", {
                            date: date(available.publishedAt),
                          })}
                        </span>
                      ) : null}
                    </div>
                    <p>
                      {t("settings.updates.available", {
                        version: available.version,
                      })}
                    </p>
                    <h4 className="section-title">
                      {t("settings.updates.releaseNotes")}
                    </h4>
                    <pre className="release-notes">
                      {available.notes || t("settings.updates.noNotes")}
                    </pre>
                    {installed ? (
                      <div className="row-actions">
                        <span className="muted small">
                          {t("settings.updates.installed")}
                        </span>
                        <Button onClick={() => restartRequest.request()}>
                          {t("settings.updates.restart")}
                        </Button>
                      </div>
                    ) : (
                      <>
                        {progress ? (
                          <div className="stack-tight" role="status">
                            <div className="token-meter" aria-hidden="true">
                              <div
                                className="token-meter-fill"
                                style={{ width: `${percent ?? 0}%` }}
                              />
                            </div>
                            <span className="muted small">
                              {t("settings.updates.downloaded", {
                                downloaded: progress.downloaded,
                                total: progress.total ?? "?",
                              })}
                            </span>
                          </div>
                        ) : null}
                        <div className="row-actions">
                          <Button
                            onClick={() => void installUpdate()}
                            disabled={installing || !available.manifestUrl}
                          >
                            {installing
                              ? t("settings.updates.installing")
                              : t("settings.updates.downloadAndInstall")}
                          </Button>
                          {!available.manifestUrl ? (
                            <span className="muted small">
                              {t("settings.updates.notConfigured")}
                            </span>
                          ) : null}
                        </div>
                        <p className="muted small">
                          {t("settings.updates.restartHint")}
                        </p>
                      </>
                    )}
                    {installError ? (
                      <ErrorBanner
                        message={t("settings.updates.installError", {
                          error: installError,
                        })}
                      />
                    ) : null}
                  </div>
                ) : !checking &&
                  !updateError &&
                  updateResult &&
                  !updateResult.cached ? (
                  <p className="muted">{t("settings.updates.upToDate")}</p>
                ) : null}
              </Card>
            ) : null}

            {tab === "connections" ? <Integrations embedded /> : null}

            {tab === "advanced" ? (
              <>
                <Card title={t("settings.tab.advanced")}>
                  <p className="muted">
                    {t("settings.security.hint")}
                  </p>
                  <dl className="kv">
                    <dt>{t("settings.vault.schema")}</dt>
                    <dd>v{vault.schemaVersion}</dd>
                    <dt>{t("settings.vault.directory")}</dt>
                    <dd className="mono">{vault.vaultDir}</dd>
                    <dt>{t("settings.vault.database")}</dt>
                    <dd className="mono">{vault.databasePath}</dd>
                    <dt>{t("health.version")}</dt>
                    <dd>v{appVersion ?? "0.4.6"}</dd>
                  </dl>
                </Card>
                <HealthPanel />
              </>
            ) : null}
            </div>
          </div>
        </>
      ) : null}

      {!loading && !error && !vault ? (
        <EmptyState
          title={t("settings.noVault.title")}
          description={t("settings.noVault.description")}
        />
      ) : null}

      <ModelRecommendations
        open={modelDialogOpen}
        feature="embedding"
        onClose={() => setModelDialogOpen(false)}
      />
    </>
  );
}

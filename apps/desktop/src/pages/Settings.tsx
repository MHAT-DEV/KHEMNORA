import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import iconUrl from "../assets/khemnora-icon.svg";
import type {
  AppConfig,
  DownloadProgress,
  IndexReport,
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
import { useTheme, type ThemeMode } from "../theme";
import { useUpdates } from "../updates";
import "./workspace.css";

type ReindexKind = "refresh" | "rebuild";

const THEMES: ThemeMode[] = ["light", "dark", "system"];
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
  const { t, language, setting: languageSetting, setLanguage, date } = useI18n();
  const { mode, setMode } = useTheme();
  const {
    channel,
    setChannel,
    autoCheck,
    setAutoCheck,
    available,
    checking,
    error: updateError,
    lastChecked,
    check,
  } = useUpdates();

  const [config, setConfig] = useState<AppConfig | null>(null);
  const [vault, setVault] = useState<VaultInfo | null>(null);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [reindexing, setReindexing] = useState<ReindexKind | null>(null);
  const [report, setReport] = useState<IndexReport | null>(null);
  const [reindexError, setReindexError] = useState<string | null>(null);

  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<DownloadProgress | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);
  const [installed, setInstalled] = useState(false);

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
    } catch (err) {
      setReindexError(String(err));
    } finally {
      setReindexing(null);
    }
  }

  async function installUpdate() {
    if (!available?.manifestUrl) return;
    setInstalling(true);
    setInstallError(null);
    setProgress(null);
    setInstalled(false);
    try {
      await api.installUpdate(available.manifestUrl, available.version);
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
          <Card title={t("settings.appearance.title")}>
            <p className="muted">{t("settings.appearance.description")}</p>
            <div className="segmented" role="group" aria-label={t("settings.appearance.title")}>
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
              {t("settings.language.current", { language: languageLabel(language) })}
            </p>
          </Card>

          <Card title={t("settings.updates.title")}>
            <p className="muted">{t("settings.updates.description")}</p>
            <dl className="kv">
              <dt>{t("settings.updates.currentVersion")}</dt>
              <dd>
                <Badge tone="neutral">v{appVersion ?? "0.1.0"}</Badge>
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
                  <option value="stable">{t("settings.updates.channelStable")}</option>
                  <option value="beta">{t("settings.updates.channelBeta")}</option>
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
                  onClick={() => void check(true)}
                  disabled={checking || installing}
                >
                  {checking
                    ? t("settings.updates.checking")
                    : t("settings.updates.check")}
                </Button>
              </div>
            </div>
            <p className="muted small">
              {channel === "beta"
                ? t("settings.updates.channelBetaHint")
                : t("settings.updates.channelStableHint")}
              {lastChecked
                ? ` · ${t("settings.updates.lastChecked", {
                    date: date(new Date(lastChecked).toISOString()),
                  })}`
                : ""}
            </p>

            {updateError ? (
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
                    <Badge tone="warn">{t("settings.updates.prerelease")}</Badge>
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
                    <Button onClick={() => void api.restartApp()}>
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
                        disabled={
                          installing || !available.manifestUrl
                        }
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
                    <p className="muted small">{t("settings.updates.restartHint")}</p>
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
            ) : !checking && !updateError && lastChecked ? (
              <p className="muted">{t("settings.updates.upToDate")}</p>
            ) : null}
          </Card>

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

          <Card title={t("settings.ai.title")}>
            <dl className="kv">
              <dt>{t("settings.ai.model")}</dt>
              <dd>
                {config.aiConfigured ? (
                  <Badge tone="good">
                    {config.aiModel ?? t("settings.ai.defaultModel")}
                  </Badge>
                ) : (
                  <Badge tone="neutral">{t("settings.ai.notConfigured")}</Badge>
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

          <Card title={t("settings.apiKeys.title")}>
            <p className="muted">{t("settings.apiKeys.description")}</p>
          </Card>

          <Card title={t("settings.about.title")}>
            <div className="about">
              <img className="about-logo" src={iconUrl} alt="" />
              <div>
                <div className="about-name">KHEMNORA</div>
                <div className="muted">{t("app.brandSub")}</div>
                <div className="muted small">
                  v{appVersion ?? "0.1.0"} · MIT
                </div>
              </div>
            </div>
          </Card>
        </>
      ) : null}

      {!loading && !error && !vault ? (
        <EmptyState
          title={t("settings.noVault.title")}
          description={t("settings.noVault.description")}
        />
      ) : null}
    </>
  );
}

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import { useI18n } from "../i18n";
import type {
  IndexReport,
  LocalModelFile,
  LocalModelScan,
  ModelImportProgress,
} from "../types";
import { isTauri } from "../window";
import { Notice } from "./Notice";
import { Badge, Button, Field, Loading } from "./ui";

export interface LocalModelBrowserProps {
  onEmbeddingConfigured?: (report: IndexReport) => void;
  onGenerationSelected?: () => void;
}

interface ActionMessage {
  tone: "info" | "good" | "bad";
  text: string;
}

function samePath(left: string, right: string): boolean {
  const normalize = (value: string) =>
    value.trim().replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  return normalize(left) === normalize(right);
}

function parentFolder(path: string): string {
  const value = path.trim().replace(/[\\/]+$/, "");
  const index = Math.max(value.lastIndexOf("\\"), value.lastIndexOf("/"));
  return index > 0 ? value.slice(0, index) : value;
}

function formatBytes(bytes: number, formatNumber: (value: number) => string): string {
  if (bytes < 1024) return `${formatNumber(bytes)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${formatNumber(Number(value.toFixed(digits)))} ${units[unit]}`;
}

export function LocalModelBrowser({
  onEmbeddingConfigured,
  onGenerationSelected,
}: LocalModelBrowserProps) {
  const { t, number } = useI18n();
  const [scan, setScan] = useState<LocalModelScan | null>(null);
  const [scanning, setScanning] = useState(true);
  const [scanError, setScanError] = useState<string | null>(null);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [directoryInput, setDirectoryInput] = useState("");
  const [busy, setBusy] = useState<"import" | "embedding" | "generation" | null>(
    null,
  );
  const [message, setMessage] = useState<ActionMessage | null>(null);
  const [progress, setProgress] = useState<ModelImportProgress | null>(null);
  const pickRequest = useRef(0);

  const runScan = useCallback(
    async (target?: string | null): Promise<LocalModelScan | null> => {
      setScanning(true);
      setScanError(null);
      try {
        const result = await api.modelBrowserScan(target ?? null);
        setScan(result);
        setDirectoryInput(result.directory);
        setSelectedPath((current) => {
          if (!current) return null;
          const match = result.entries.find((entry) => samePath(entry.path, current));
          return match ? match.path : null;
        });
        return result;
      } catch (error) {
        setScanError(String(error));
        return null;
      } finally {
        setScanning(false);
      }
    },
    [],
  );

  useEffect(() => {
    void runScan(null);
  }, [runScan]);

  const selected = useMemo<LocalModelFile | null>(
    () =>
      scan?.entries.find((entry) => entry.path === selectedPath) ?? null,
    [scan, selectedPath],
  );

  const choose = useCallback(
    async (kind: "file" | "directory") => {
      const request = ++pickRequest.current;
      setMessage(null);
      setScanError(null);
      let picked: string | null;
      try {
        picked = await api.modelBrowserPick(kind);
      } catch (error) {
        if (request === pickRequest.current) setScanError(String(error));
        return;
      }
      if (request !== pickRequest.current) return;
      if (!picked) {
        setMessage({ tone: "info", text: t("localModels.pickCancelled") });
        return;
      }
      if (kind === "file") {
        const result = await runScan(parentFolder(picked));
        if (request !== pickRequest.current || !result) return;
        const match = result.entries.find((entry) => samePath(entry.path, picked));
        if (match) {
          setSelectedPath(match.path);
        } else {
          setScanError(t("localModels.fileNotRecognized", { file: picked }));
        }
      } else {
        await runScan(picked);
      }
    },
    [runScan, t],
  );

  async function importSelected() {
    if (!selected) return;
    setBusy("import");
    setMessage(null);
    setProgress(null);
    let unlisten: (() => void) | null = null;
    if (isTauri()) {
      try {
        unlisten = await listen<ModelImportProgress>(
          "model-import://progress",
          (event) => setProgress(event.payload),
        );
      } catch {
        unlisten = null;
      }
    }
    try {
      const imported = await api.modelBrowserImport(selected.path);
      await runScan(null);
      setSelectedPath(imported.path);
      setMessage({
        tone: "good",
        text: t("localModels.added", { name: imported.name }),
      });
    } catch (error) {
      setMessage({
        tone: "bad",
        text: t("localModels.importFailed", {
          name: selected.name,
          error: String(error),
        }),
      });
    } finally {
      unlisten?.();
      setProgress(null);
      setBusy(null);
    }
  }

  async function applyEmbedding() {
    if (!selected) return;
    setBusy("embedding");
    setMessage(null);
    try {
      const report = await api.embeddingConfigure(selected.path);
      onEmbeddingConfigured?.(report);
      setMessage({
        tone: "good",
        text: t("localModels.embeddingApplied", {
          name: selected.name,
          scanned: number(report.memories_scanned),
          embedded: number(report.embeddings_updated),
        }),
      });
      await runScan(scan?.directory ?? null);
    } catch (error) {
      setMessage({
        tone: "bad",
        text: t("localModels.embeddingApplyFailed", {
          name: selected.name,
          error: String(error),
        }),
      });
    } finally {
      setBusy(null);
    }
  }

  async function applyGeneration() {
    if (!selected) return;
    setBusy("generation");
    setMessage(null);
    try {
      await api.generationSelectModel(selected.name);
      onGenerationSelected?.();
      setMessage({
        tone: "good",
        text: t("localModels.generationApplied", { name: selected.name }),
      });
      await runScan(scan?.directory ?? null);
    } catch (error) {
      setMessage({
        tone: "bad",
        text: t("localModels.generationApplyFailed", {
          name: selected.name,
          error: String(error),
        }),
      });
    } finally {
      setBusy(null);
    }
  }

  const blockedDuplicate =
    selected?.duplicate && !selected.inManagedDir ? selected : null;
  const blockedIncompatible =
    selected && !selected.compatible ? selected : null;
  const canImport =
    selected && selected.compatible && !selected.duplicate && !selected.inManagedDir;
  const canUse = selected && selected.compatible && selected.inManagedDir;
  const progressPercent =
    progress && progress.totalBytes > 0
      ? Math.min(100, Math.round((progress.copiedBytes / progress.totalBytes) * 100))
      : 0;

  return (
    <section className="model-browser" aria-labelledby="local-models-title">
      <div className="model-browser-head">
        <div>
          <h3 id="local-models-title" className="section-title">
            {t("localModels.title")}
          </h3>
          <p className="muted">{t("localModels.description")}</p>
          {scan ? (
            <p className="muted small model-dir-line">
              <span>{t("localModels.managedDir")}:</span>{" "}
              <code className="mono">{scan.managedDirectory}</code>
            </p>
          ) : null}
        </div>
        <div className="pill-row model-browser-actions">
          <Button
            type="button"
            variant="primary"
            onClick={() => void choose("file")}
            disabled={scanning || busy !== null}
          >
            {t("localModels.browseFiles")}
          </Button>
          <Button
            type="button"
            variant="ghost"
            onClick={() => void choose("directory")}
            disabled={scanning || busy !== null}
          >
            {t("localModels.browseFolder")}
          </Button>
          <Button
            type="button"
            variant="ghost"
            onClick={() => void runScan(scan?.directory ?? null)}
            disabled={scanning || busy !== null}
          >
            {t("localModels.refresh")}
          </Button>
        </div>
      </div>

      <details className="advanced-disclosure model-path-disclosure">
        <summary>{t("localModels.advancedPath")}</summary>
        <form
          className="inline-form model-path-form"
          onSubmit={(event) => {
            event.preventDefault();
            const value = directoryInput.trim();
            if (value) void runScan(value);
          }}
        >
          <Field label={t("localModels.pathLabel")} hint={t("localModels.pathPlaceholder")}>
            <input
              type="text"
              value={directoryInput}
              onChange={(event) => setDirectoryInput(event.target.value)}
              placeholder={t("localModels.pathPlaceholder")}
              spellCheck={false}
            />
          </Field>
          <Button type="submit" variant="ghost" disabled={scanning || busy !== null}>
            {t("localModels.scanPath")}
          </Button>
        </form>
      </details>

      {scanError ? <Notice tone="bad">{scanError}</Notice> : null}
      {message && !selected ? (
        <Notice tone={message.tone === "bad" ? "bad" : message.tone === "good" ? "good" : "info"}>
          {message.text}
        </Notice>
      ) : null}

      {scanning && !scan ? (
        <Loading label={t("localModels.scanning")} />
      ) : scan ? (
        <>
          {scan.truncated ? <Notice tone="info">{t("localModels.truncated")}</Notice> : null}
          {scan.unsupportedCount > 0 ? (
            <p className="muted small">
              {t("localModels.unsupportedCount", {
                count: number(scan.unsupportedCount),
              })}
            </p>
          ) : null}
          {scan.entries.length === 0 ? (
            <div className="empty-inline">
              <p><strong>{t("localModels.emptyTitle")}</strong></p>
              <p className="muted">{t("localModels.emptyDescription")}</p>
            </div>
          ) : (
            <ul className="model-list" aria-label={t("localModels.listLabel")}>
              {scan.entries.map((entry) => {
                const isSelected = entry.path === selectedPath;
                return (
                  <li key={entry.path}>
                    <button
                      type="button"
                      className={`model-row${isSelected ? " selected" : ""}`}
                      aria-pressed={isSelected}
                      onClick={() => {
                        setSelectedPath(entry.path);
                        setMessage(null);
                      }}
                    >
                      <span className="model-row-main">
                        <span className="model-row-name">{entry.name}</span>
                        <span className="model-row-meta">
                          {entry.format} <span>{formatBytes(entry.sizeBytes, (value) => number(value))}</span>
                        </span>
                      </span>
                      <span className="model-row-badges">
                        {entry.compatible ? (
                          <Badge tone="good">{t("localModels.compatible")}</Badge>
                        ) : (
                          <Badge tone="bad">{t("localModels.incompatible")}</Badge>
                        )}
                        {entry.duplicate ? (
                          <Badge tone="warn">{t("localModels.duplicateBadge")}</Badge>
                        ) : null}
                        {entry.inManagedDir ? (
                          <Badge tone="neutral">{t("localModels.inLibrary")}</Badge>
                        ) : null}
                        {entry.selectedEmbedding ? (
                          <Badge tone="info">{t("localModels.selectedEmbedding")}</Badge>
                        ) : null}
                        {entry.selectedGeneration ? (
                          <Badge tone="info">{t("localModels.selectedGeneration")}</Badge>
                        ) : null}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}

          {selected ? (
            <section
              className="model-details"
              aria-label={t("localModels.detailsTitle")}
            >
              <h4 className="section-title">{selected.name}</h4>
              <dl className="kv">
                <dt>{t("localModels.format")}</dt>
                <dd>{selected.format}</dd>
                <dt>{t("localModels.size")}</dt>
                <dd>{formatBytes(selected.sizeBytes, (value) => number(value))}</dd>
                <dt>{t("localModels.location")}</dt>
                <dd className="mono">{selected.directory}</dd>
                <dt>{t("localModels.status")}</dt>
                <dd>
                  {!selected.compatible
                    ? t("localModels.reasonUnsupported")
                    : selected.inManagedDir
                      ? t("localModels.registered")
                      : t("localModels.notRegistered")}
                </dd>
              </dl>

              {blockedIncompatible ? (
                <Notice tone="bad">
                  {blockedIncompatible.reason ?? t("localModels.blockedIncompatible")}
                </Notice>
              ) : null}
              {blockedDuplicate ? (
                <Notice tone="bad">
                  {t("localModels.blockedDuplicate", {
                    name: blockedDuplicate.duplicateOf ?? blockedDuplicate.name,
                  })}
                </Notice>
              ) : null}

              <div
                className="pill-row model-details-actions"
                role="group"
                aria-label={t("localModels.actionsLabel")}
              >
                {canImport ? (
                  <Button
                    type="button"
                    variant="primary"
                    disabled={busy !== null}
                    onClick={() => void importSelected()}
                  >
                    {busy === "import" ? t("localModels.adding") : t("localModels.add")}
                  </Button>
                ) : null}
                {canUse ? (
                  <>
                    <Button
                      type="button"
                      variant="primary"
                      disabled={busy !== null}
                      onClick={() => void applyEmbedding()}
                    >
                      {busy === "embedding"
                        ? t("localModels.applying")
                        : t("localModels.useEmbedding")}
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      disabled={busy !== null}
                      onClick={() => void applyGeneration()}
                    >
                      {busy === "generation"
                        ? t("localModels.applying")
                        : t("localModels.useGeneration")}
                    </Button>
                  </>
                ) : null}
              </div>

              {progress && busy === "import" ? (
                <div className="import-progress" role="status" aria-live="polite">
                  <p className="small">
                    {t("localModels.importProgress", {
                      name: progress.name,
                      percent: progressPercent,
                    })}{" "}
                    <span className="muted">
                      {t("localModels.importProgressBytes", {
                        copied: formatBytes(progress.copiedBytes, (value) => number(value)),
                        total: formatBytes(progress.totalBytes, (value) => number(value)),
                      })}
                    </span>
                  </p>
                  <div
                    className="progress-track"
                    role="progressbar"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={progressPercent}
                    aria-label={progress.name}
                  >
                    <div className="progress-fill" style={{ width: `${progressPercent}%` }} />
                  </div>
                </div>
              ) : null}

              {message ? (
                <div className="model-details-feedback">
                  <Notice
                    tone={
                      message.tone === "bad"
                        ? "bad"
                        : message.tone === "good"
                          ? "good"
                          : "info"
                    }
                  >
                    {message.text}
                  </Notice>
                </div>
              ) : null}
            </section>
          ) : (
            <p className="muted small">{t("localModels.selectPrompt")}</p>
          )}
        </>
      ) : null}
    </section>
  );
}

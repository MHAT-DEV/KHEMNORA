import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type {
  HfIdentity,
  HfModelInfo,
  ModelAssessment,
  ModelFeature,
  ModelFile,
  ModelProgress,
  ModelRecommendation,
} from "../types";
import { isTauri } from "../window";
import { ConfirmDialog } from "./ConfirmDialog";
import { Dialog } from "./Dialog";
import { formatBytes } from "./format";
import { Badge, Button, ErrorBanner, Field, Loading } from "./ui";

/** Smallest published GGUF file, the one the runtime would load. */
export function primaryGguf(model: HfModelInfo): ModelFile | null {
  const files = model.files
    .filter((file) => file.name.toLowerCase().endsWith(".gguf"))
    .sort(
      (a, b) =>
        (a.size ?? Number.MAX_SAFE_INTEGER) -
        (b.size ?? Number.MAX_SAFE_INTEGER),
    );
  return files[0] ?? null;
}

/**
 * Contextual Hugging Face recommendations. It is opened from a feature that
 * needs a model; nothing is downloaded until the user confirms one file.
 */
export function ModelRecommendations({
  open,
  feature = "embedding",
  onClose,
}: {
  open: boolean;
  feature?: ModelFeature;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [recommendation, setRecommendation] = useState<ModelRecommendation | null>(
    null,
  );
  const [identity, setIdentity] = useState<HfIdentity | null>(null);
  const [installed, setInstalled] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [token, setToken] = useState("");
  const [authBusy, setAuthBusy] = useState(false);
  const [authError, setAuthError] = useState<string | null>(null);
  const [pending, setPending] = useState<ModelAssessment | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<ModelProgress | null>(null);
  const [downloadError, setDownloadError] = useState<string | null>(null);
  const [downloaded, setDownloaded] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [next, status, files] = await Promise.all([
        api.modelRecommendations(feature),
        api.modelIdentityStatus(),
        api.modelInstalled(),
      ]);
      setRecommendation(next);
      setIdentity(status);
      setInstalled(files);
    } catch (loadError) {
      setError(String(loadError));
    } finally {
      setLoading(false);
    }
  }, [feature]);

  useEffect(() => {
    if (open) void load();
  }, [open, load]);

  // Progress comes from the backend task, not from polling.
  useEffect(() => {
    if (!open || !isTauri()) return;
    let stop: (() => void) | undefined;
    let cancelled = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<ModelProgress>("model://progress", (event) =>
          setProgress(event.payload),
        ),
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
  }, [open]);

  async function connect() {
    setAuthBusy(true);
    setAuthError(null);
    try {
      setIdentity(await api.modelConnectIdentity(token));
      // The token is not kept in the UI after it is stored.
      setToken("");
      await load();
    } catch (connectError) {
      setAuthError(String(connectError));
    } finally {
      setAuthBusy(false);
    }
  }

  async function disconnect() {
    setAuthBusy(true);
    setAuthError(null);
    try {
      setIdentity(await api.modelDisconnectIdentity());
    } catch (disconnectError) {
      setAuthError(String(disconnectError));
    } finally {
      setAuthBusy(false);
    }
  }

  async function download(assessment: ModelAssessment) {
    const file = primaryGguf(assessment.model);
    if (!file) return;
    setDownloading(true);
    setDownloadError(null);
    setProgress(null);
    setDownloaded(null);
    try {
      const outcome = await api.modelDownload(
        assessment.model.id,
        file.name,
        file.sha256,
        true,
      );
      if (outcome.status === "completed") {
        setDownloaded(outcome.path);
        setInstalled(await api.modelInstalled());
      } else if (outcome.status === "paused") {
        setDownloadError(
          t("models.paused", { done: formatBytes(outcome.downloaded) }),
        );
      } else if (outcome.status === "interrupted") {
        setDownloadError(
          t("models.interrupted", { done: formatBytes(outcome.downloaded) }),
        );
      } else {
        setDownloadError(t("models.cancelled"));
      }
    } catch (downloadFailure) {
      setDownloadError(String(downloadFailure));
    } finally {
      setDownloading(false);
    }
  }

  const pendingFile = pending ? primaryGguf(pending.model) : null;

  return (
    <>
      <Dialog
        open={open}
        title={t("models.title")}
        description={t("models.description")}
        onClose={onClose}
        busy={downloading}
        size="large"
        footer={
          <Button variant="ghost" onClick={onClose} disabled={downloading}>
            {t("common.close")}
          </Button>
        }
      >
        {loading ? (
          <Loading label={t("models.loading")} />
        ) : error ? (
          <div className="stack-tight">
            <ErrorBanner message={error} />
            <Button variant="ghost" onClick={() => void load()}>
              {t("common.refresh")}
            </Button>
          </div>
        ) : recommendation ? (
          <div className="model-hub">
            <p className="muted">{recommendation.explanation}</p>
            <p className="muted small">
              {t("models.hardware", {
                cpus: recommendation.hardware.cpus,
                memory: formatBytes(recommendation.hardware.totalMemoryBytes),
                gpu:
                  recommendation.hardware.gpus[0]?.name ?? t("models.noGpu"),
                acceleration: recommendation.hardware.acceleration,
              })}
            </p>
            <p className="muted small">{t("models.metadataOnly")}</p>

            <div className="model-identity">
              <div>
                <strong>
                  {identity?.connected
                    ? t("models.identity.user")
                    : t("models.identity.anonymous")}
                </strong>
                <p className="muted small">{t("models.identity.hint")}</p>
              </div>
              {identity?.connected ? (
                <Button
                  variant="ghost"
                  onClick={() => void disconnect()}
                  disabled={authBusy}
                >
                  {t("models.identity.disconnect")}
                </Button>
              ) : null}
            </div>
            {!identity?.connected ? (
              <div className="stack-tight">
                <Field
                  label={t("models.identity.token")}
                  hint={t("models.identity.tokenHint")}
                >
                  <input
                    type="password"
                    value={token}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(event) => setToken(event.target.value)}
                  />
                </Field>
                <Button
                  variant="ghost"
                  onClick={() => void connect()}
                  disabled={authBusy || token.trim().length === 0}
                >
                  {t("models.identity.connect")}
                </Button>
              </div>
            ) : null}
            {authError ? <ErrorBanner message={authError} /> : null}

            {installed.length > 0 ? (
              <div className="notice notice-good">
                {t("models.installed", { models: installed.join(", ") })}
              </div>
            ) : null}

            {recommendation.models.length === 0 ? (
              <p className="muted">{t("models.none")}</p>
            ) : (
              <ul className="model-list">
                {recommendation.models.map((assessment) => {
                  const file = primaryGguf(assessment.model);
                  return (
                    <li key={assessment.model.id} className="model-card">
                      <div className="model-card-head">
                        <strong>{assessment.model.id}</strong>
                        <Badge
                          tone={
                            assessment.compatibility === "verified"
                              ? "good"
                              : "warn"
                          }
                        >
                          {t(`models.compatibility.${assessment.compatibility}`)}
                        </Badge>
                        {assessment.model.license ? (
                          <Badge tone="neutral">{assessment.model.license}</Badge>
                        ) : null}
                        {assessment.model.gated || assessment.model.private ? (
                          <Badge tone="warn">{t("models.gated")}</Badge>
                        ) : null}
                      </div>
                      {assessment.model.description ? (
                        <p className="muted">{assessment.model.description}</p>
                      ) : null}
                      <p>{assessment.reason}</p>
                      <div className="model-card-meta muted small">
                        <span>
                          {t("models.task")}:{" "}
                          {assessment.model.pipelineTag ?? t("models.unknown")}
                        </span>
                        <span>
                          {t("models.downloads")}: {assessment.model.downloads}
                        </span>
                        <span>
                          {t("models.size")}: {formatBytes(file?.size)}
                        </span>
                        <span>
                          {t("models.memoryEstimate")}:{" "}
                          {formatBytes(assessment.estimatedMemoryBytes)}
                        </span>
                      </div>
                      {assessment.fitsMemory === false ? (
                        <p className="muted small">{t("models.mayNotFit")}</p>
                      ) : null}
                      <div className="row-actions">
                        <Button
                          variant="ghost"
                          disabled={downloading || !file}
                          onClick={() => setPending(assessment)}
                        >
                          {t("models.download")}
                        </Button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}

            {downloading ? (
              <div className="stack-tight" role="status" aria-live="polite">
                <div className="token-meter" aria-hidden="true">
                  <div
                    className="token-meter-fill"
                    style={{
                      width: progress?.total
                        ? `${Math.round(
                            (progress.downloaded / progress.total) * 100,
                          )}%`
                        : "100%",
                    }}
                  />
                </div>
                <span className="muted small">
                  {t("models.downloading", {
                    done: formatBytes(progress?.downloaded ?? 0),
                    total: formatBytes(progress?.total),
                  })}
                </span>
                <div className="row-actions">
                  <Button
                    variant="ghost"
                    onClick={() => void api.modelPauseDownload()}
                  >
                    {t("models.pause")}
                  </Button>
                  <Button
                    variant="ghost"
                    onClick={() => void api.modelCancelDownload()}
                  >
                    {t("common.cancel")}
                  </Button>
                </div>
              </div>
            ) : null}
            {downloadError ? <ErrorBanner message={downloadError} /> : null}
            {downloaded ? (
              <div className="notice notice-good">
                {t("models.downloaded", { path: downloaded })}
              </div>
            ) : null}
          </div>
        ) : null}
      </Dialog>

      <ConfirmDialog
        open={pending !== null}
        title={t("models.confirmTitle")}
        description={
          pending ? (
            <div className="stack-tight">
              <p>
                {t("models.confirmDescription", {
                  model: pending.model.id,
                  file: pendingFile?.name ?? "",
                  size: formatBytes(pendingFile?.size),
                })}
              </p>
              <p className="muted small">
                {identity?.connected
                  ? t("models.identity.user")
                  : t("models.identity.anonymous")}
              </p>
              <p className="muted small">{t("models.noAutoDownload")}</p>
            </div>
          ) : undefined
        }
        confirmLabel={t("models.confirmDownload")}
        onCancel={() => setPending(null)}
        onConfirm={() => {
          const target = pending;
          setPending(null);
          if (target) void download(target);
        }}
      />
    </>
  );
}

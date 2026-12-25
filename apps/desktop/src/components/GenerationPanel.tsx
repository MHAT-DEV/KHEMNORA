import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type {
  GenerationConfig,
  GenerationOutcome,
  GenerationStatus,
  RuntimeEvidence,
} from "../types";
import { isTauri } from "../window";
import { Notice } from "./Notice";
import { Badge, Button, Card, ErrorBanner, Field, Loading } from "./ui";

function fileName(path: string | null): string {
  if (!path) return "";
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] ?? "";
}

function statusTone(status: string): "neutral" | "good" | "warn" | "bad" {
  switch (status) {
    case "inference_verified":
    case "load_verified":
      return "good";
    case "unsupported":
    case "load_failed":
      return "bad";
    case "metadata_compatible":
      return "warn";
    default:
      return "neutral";
  }
}

/**
 * Local GGUF text generation on the Settings page.
 *
 * Streamed fragments arrive from the backend event channel; the final
 * outcome comes from the command itself. Nothing is sent off the machine and
 * the output is not stored.
 */
export function GenerationPanel() {
  const { t } = useI18n();
  const [status, setStatus] = useState<GenerationStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [prompt, setPrompt] = useState("");
  const [output, setOutput] = useState("");
  const [running, setRunning] = useState(false);
  const [outcome, setOutcome] = useState<GenerationOutcome | null>(null);
  const [evidence, setEvidence] = useState<RuntimeEvidence | null>(null);
  const [maxTokens, setMaxTokens] = useState("128");
  const [temperature, setTemperature] = useState("0.8");
  const [contextLength, setContextLength] = useState("4096");
  const [selectedModel, setSelectedModel] = useState("");
  const [selectNotice, setSelectNotice] = useState<string | null>(null);
  const [selecting, setSelecting] = useState(false);
  // The editable settings start from the stored configuration, once.
  const initialized = useRef(false);

  const refresh = useCallback(async () => {
    try {
      const next = await api.generationStatus();
      setStatus(next);
      setSelectedModel((current) => current || fileName(next.modelPath));
      if (!initialized.current) {
        initialized.current = true;
        setMaxTokens(String(next.config.max_tokens));
        setTemperature(String(next.config.temperature));
        setContextLength(String(next.config.context_length));
      }
    } catch (loadError) {
      setError(String(loadError));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Streamed fragments come from the backend, not from splitting a finished
  // response in the UI.
  useEffect(() => {
    if (!isTauri()) return;
    let stop: (() => void) | undefined;
    let cancelled = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<string>("generation://token", (event) =>
          setOutput((previous) => previous + event.payload),
        ),
      )
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      })
      .catch(() => {
        // Without the event bridge the final text still comes back from the
        // command; only live streaming is lost.
      });
    return () => {
      cancelled = true;
      stop?.();
    };
  }, []);

  async function selectModel() {
    if (!selectedModel) return;
    setSelecting(true);
    setError(null);
    setSelectNotice(null);
    setEvidence(null);
    try {
      setStatus(await api.generationSelectModel(selectedModel));
      setSelectNotice(t("settings.generation.selected", { model: selectedModel }));
    } catch (selectError) {
      setError(String(selectError));
    } finally {
      setSelecting(false);
    }
  }

  async function run() {
    if (!status || !prompt.trim()) return;
    setRunning(true);
    setError(null);
    setOutput("");
    setOutcome(null);
    const parsedTokens = Number.parseInt(maxTokens, 10);
    const parsedTemperature = Number.parseFloat(temperature);
    const parsedContext = Number.parseInt(contextLength, 10);
    const config: GenerationConfig = {
      ...status.config,
      max_tokens: Number.isFinite(parsedTokens)
        ? parsedTokens
        : status.config.max_tokens,
      temperature: Number.isFinite(parsedTemperature)
        ? parsedTemperature
        : status.config.temperature,
      context_length: Number.isFinite(parsedContext)
        ? parsedContext
        : status.config.context_length,
    };
    try {
      const result = await api.generationRun(prompt, config);
      setOutcome(result);
      // The backend is authoritative for the final text.
      setOutput(result.text);
    } catch (runError) {
      setError(String(runError));
    } finally {
      setRunning(false);
    }
  }

  async function cancel() {
    try {
      await api.generationCancel();
    } catch (cancelError) {
      setError(String(cancelError));
    }
  }

  async function verify() {
    setError(null);
    setEvidence(null);
    try {
      const result = await api.generationVerify();
      setEvidence(result);
      await refresh();
    } catch (verifyError) {
      setError(String(verifyError));
    }
  }

  return (
    <Card title={t("settings.generation.title")}>
      <p className="muted">{t("settings.generation.description")}</p>
      {status ? (
        <>
          <dl className="kv">
            <dt>{t("settings.generation.model")}</dt>
            <dd className="mono">
              {status.modelPath ?? t("settings.generation.noModel")}
            </dd>
            <dt>{t("settings.generation.backend")}</dt>
            <dd>
              <Badge tone={status.gpuUsable ? "info" : "neutral"}>
                {status.acceleration}
              </Badge>{" "}
              <span className="muted small">{status.backend}</span>
            </dd>
            <dt>{t("settings.generation.status")}</dt>
            <dd>
              <Badge tone={statusTone(status.runtimeStatus)}>
                {status.runtimeStatus}
              </Badge>
            </dd>
          </dl>
          {status.backendNote ? (
            <p className="muted small">{status.backendNote}</p>
          ) : null}
          {selectNotice ? <Notice tone="good">{selectNotice}</Notice> : null}
          {error ? <ErrorBanner message={error} /> : null}
          {status.installedModels.length === 0 ? (
            <p className="muted small">{t("settings.generation.noModels")}</p>
          ) : (
            <div className="pill-row">
              <select
                value={selectedModel}
                onChange={(event) => setSelectedModel(event.target.value)}
                aria-label={t("settings.generation.model")}
              >
                {status.installedModels.map((model) => (
                  <option key={model} value={model}>
                    {model}
                  </option>
                ))}
              </select>
              <Button
                variant="ghost"
                onClick={selectModel}
                disabled={!selectedModel || selecting}
              >
                {t("settings.generation.select")}
              </Button>
              <Button
                variant="ghost"
                onClick={verify}
                disabled={!status.modelInstalled || running}
              >
                {t("settings.generation.verify")}
              </Button>
            </div>
          )}
          <Field label={t("settings.generation.prompt")}>
            <textarea
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
              placeholder={t("settings.generation.promptPlaceholder")}
              rows={3}
            />
          </Field>
          <div className="pill-row">
            <Field label={t("settings.generation.maxTokens")}>
              <input
                value={maxTokens}
                onChange={(event) => setMaxTokens(event.target.value)}
                inputMode="numeric"
              />
            </Field>
            <Field label={t("settings.generation.temperature")}>
              <input
                value={temperature}
                onChange={(event) => setTemperature(event.target.value)}
                inputMode="decimal"
              />
            </Field>
            <Field label={t("settings.generation.contextLength")}>
              <input
                value={contextLength}
                onChange={(event) => setContextLength(event.target.value)}
                inputMode="numeric"
              />
            </Field>
          </div>
          <div className="pill-row">
            <Button onClick={run} disabled={running || !prompt.trim() || !status.modelInstalled}>
              {running ? t("settings.generation.running") : t("settings.generation.run")}
            </Button>
            <Button variant="danger" onClick={cancel} disabled={!running}>
              {t("settings.generation.cancel")}
            </Button>
          </div>
          {outcome ? (
            <p className="muted small" role="status">
              {outcome.finish === "cancelled"
                ? t("settings.generation.cancelled", {
                    tokens: outcome.generated_tokens,
                  })
                : t("settings.generation.completed", {
                    finish: outcome.finish,
                    tokens: outcome.generated_tokens,
                    ms: outcome.elapsed_ms,
                  })}
            </p>
          ) : null}
          <Field label={t("settings.generation.output")}>
            <pre className="detail-pre" aria-live="polite">
              {output || t("settings.generation.emptyOutput")}
            </pre>
          </Field>
          {evidence ? (
            <p className="muted small">
              {t("settings.generation.verified", { status: evidence.status })}:{" "}
              {evidence.detail}
            </p>
          ) : null}
        </>
      ) : (
        <Loading />
      )}
      <p className="muted small">{t("settings.generation.hint")}</p>
    </Card>
  );
}

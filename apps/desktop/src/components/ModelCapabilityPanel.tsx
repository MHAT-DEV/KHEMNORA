import { Fragment, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { useI18n, type MessageKey } from "../i18n";
import type { CapabilityLevel, CapabilityReport, MemoryAiStatus } from "../types";
import { Badge, Button, Card, ErrorBanner } from "./ui";

function levelTone(level: CapabilityLevel): "good" | "info" | "neutral" | "warn" | "bad" {
  switch (level) {
    case "quality_evaluated":
      return "good";
    case "inference_verified":
      return "info";
    case "task_compatible":
      return "neutral";
    case "runtime_compatible":
      return "warn";
    case "unsupported":
      return "bad";
    default:
      return "neutral";
  }
}

/**
 * Explicit capability evaluation of the configured local model.
 *
 * A model that loads is not automatically good at a task, so each task shows
 * the evidence level the fixed probes actually reached.
 */
export function ModelCapabilityPanel() {
  const { t } = useI18n();
  const [status, setStatus] = useState<MemoryAiStatus | null>(null);
  const [report, setReport] = useState<CapabilityReport | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Ignore a late reply that belongs to an older run.
  const runId = useRef(0);

  useEffect(() => {
    let live = true;
    api
      .memoryAiStatus()
      .then((next) => {
        if (live) setStatus(next);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      });
    return () => {
      live = false;
    };
  }, []);

  async function run(): Promise<void> {
    const id = ++runId.current;
    setRunning(true);
    setError(null);
    setReport(null);
    try {
      const next = await api.memoryAiCapability();
      if (runId.current === id) setReport(next);
    } catch (cause) {
      if (runId.current === id) setError(String(cause));
    } finally {
      if (runId.current === id) setRunning(false);
    }
  }

  async function stop(): Promise<void> {
    try {
      await api.memoryAiCancel();
    } catch (cause) {
      setError(String(cause));
    }
  }

  const available = status?.available ?? false;
  const failed = report?.outcomes.filter((outcome) => !outcome.passed) ?? [];

  return (
    <Card title={t("capability.title")}>
      <p className="muted">{t("capability.subtitle")}</p>
      <div className="row-actions">
        <Badge tone={available ? "good" : "warn"}>
          {available
            ? (status?.model ?? t("capability.compatible"))
            : t("capability.noProvider")}
        </Badge>
        <Button onClick={() => void run()} disabled={!available || running}>
          {running ? t("capability.evaluating") : t("capability.evaluate")}
        </Button>
        {running ? (
          <Button variant="ghost" onClick={() => void stop()}>
            {t("capability.stop")}
          </Button>
        ) : null}
      </div>
      {error ? <ErrorBanner message={error} /> : null}
      {report ? (
        <div className="detail-stack">
          <div className="row-actions">
            <Badge
              tone={
                report.runtime.compatible === true
                  ? "good"
                  : report.runtime.compatible === false
                    ? "bad"
                    : "neutral"
              }
            >
              {t("capability.runtime")}:{" "}
              {report.runtime.compatible === true
                ? t("capability.compatible")
                : report.runtime.compatible === false
                  ? t("capability.unsupported")
                  : t("capability.unknown")}
            </Badge>
            <span className="muted small">{report.runtime.detail}</span>
          </div>
          <dl className="kv">
            {report.tasks.map((task) => (
              <Fragment key={task.task}>
                <dt>{t(`capability.task.${task.task}` as MessageKey)}</dt>
                <dd>
                  <Badge tone={levelTone(task.level)}>
                    {t(`capability.level.${task.level}` as MessageKey)}
                  </Badge>{" "}
                  <span className="muted small">
                    {task.passed}/{task.probes} {t("capability.probes")}
                  </span>
                </dd>
              </Fragment>
            ))}
          </dl>
          {failed.length > 0 ? (
            <details>
              <summary>
                {t("capability.failedProbes")} ({failed.length})
              </summary>
              <ul className="list">
                {failed.map((outcome) => (
                  <li key={outcome.id}>
                    <strong>{outcome.id}</strong>{" "}
                    <span className="muted">{outcome.detail}</span>
                  </li>
                ))}
              </ul>
            </details>
          ) : null}
        </div>
      ) : null}
    </Card>
  );
}

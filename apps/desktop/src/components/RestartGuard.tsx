import { useSyncExternalStore } from "react";
import { useI18n } from "../i18n";
import { restartRequest } from "../window";
import { Dialog } from "./Dialog";
import { Button } from "./ui";

/**
 * Single dialog for updater-triggered restarts. It is mounted once at the app
 * root and mirrors the close guard: restart waits for unsaved work and for
 * in-flight vault operations, and a failed save keeps the app running.
 */
export function RestartGuard() {
  const { t } = useI18n();
  const state = useSyncExternalStore(
    restartRequest.subscribe,
    restartRequest.getSnapshot,
  );
  const open = state.phase !== "idle";
  const busy = state.phase === "saving" || state.phase === "restarting";
  const blockedByPending = state.pending.length > 0;

  return (
    <Dialog
      open={open}
      title={t("window.restartTitle")}
      description={
        state.dirty.length > 0
          ? t("window.restartDescription", { count: state.dirty.length })
          : t("window.restartPendingHint")
      }
      onClose={() => restartRequest.cancel()}
      busy={busy}
      size="small"
      initialFocus="footer-first"
      footer={
        <>
          <Button
            variant="ghost"
            onClick={() => restartRequest.cancel()}
            disabled={busy}
          >
            {t("window.keepEditing")}
          </Button>
          <Button
            variant="danger"
            onClick={() => void restartRequest.discardAndRestart()}
            disabled={busy || blockedByPending}
          >
            {t("window.restartDiscard")}
          </Button>
          <Button
            onClick={() => void restartRequest.saveAndRestart()}
            disabled={busy || !state.canSave || blockedByPending}
          >
            {state.phase === "saving"
              ? t("window.restartSaving")
              : t("window.restartSave")}
          </Button>
        </>
      }
    >
      {state.dirty.length > 0 ? (
        <ul className="restart-dirty">
          {state.dirty.map((message, index) => (
            <li key={`${index}-${message}`}>{message}</li>
          ))}
        </ul>
      ) : null}
      {blockedByPending ? (
        <>
          <p className="muted">{t("window.restartPending")}</p>
          <ul className="restart-dirty">
            {state.pending.map((label, index) => (
              <li key={`${index}-${label}`} className="mono-small">
                {label}
              </li>
            ))}
          </ul>
        </>
      ) : null}
      {state.error ? (
        <p role="alert">
          {t("window.restartSaveFailed", { error: state.error })}
        </p>
      ) : null}
    </Dialog>
  );
}

// Bounded cross-process reconciliation.
//
// Tauri events only cover this webview. The CLI, MCP servers, indexers and
// maintenance tasks are separate processes, so the desktop compares a cheap
// vault change token instead of polling whole lists:
// - one in-flight check at a time,
// - paused while the window is hidden,
// - an immediate check on focus or visibility,
// - a change publishes one `vault.changed` event; every view reloads from the
//   backend (the authoritative state) rather than trusting an event payload.

import { useEffect, useState } from "react";
import { api } from "../api";
import { appEvents } from "../events";
import { useI18n } from "../i18n";

export type SyncStatus = "connecting" | "live" | "offline";

export const SYNC_INTERVAL_MS = 5_000;

export function VaultSync({ intervalMs = SYNC_INTERVAL_MS }: { intervalMs?: number }) {
  const { t } = useI18n();
  const [status, setStatus] = useState<SyncStatus>("connecting");

  useEffect(() => {
    let stopped = false;
    let inFlight = false;
    let digest: string | null = null;
    let vault: string | null = null;

    async function check() {
      if (stopped || inFlight || document.hidden) return;
      inFlight = true;
      try {
        const revision = await api.vaultRevision();
        if (stopped) return;
        setStatus("live");
        const switched = vault !== null && revision.vault !== vault;
        if (digest !== null && (revision.digest !== digest || switched)) {
          appEvents.emit({
            type: "vault.changed",
            origin: "sync",
            resource: "vault",
            id: `sync:${revision.vault}:${revision.digest}`,
            sequence: revision.sequence,
            digest: revision.digest,
            detail: { previousDigest: digest, vault: revision.vault, switched },
          });
        }
        digest = revision.digest;
        vault = revision.vault;
      } catch {
        // A closed vault or a transient lock contending with a writer is not
        // fatal: keep the last known state and retry on the next tick.
        if (!stopped) setStatus("offline");
      } finally {
        inFlight = false;
      }
    }

    void check();
    const timer = window.setInterval(() => void check(), intervalMs);
    const onVisible = () => {
      if (!document.hidden) void check();
    };
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", onVisible);
    return () => {
      stopped = true;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onVisible);
    };
  }, [intervalMs]);

  const tone = status === "live" ? "ok" : status === "offline" ? "bad" : "pending";
  return (
    <span
      className="sync-status"
      role="status"
      aria-live="polite"
      title={t(`sync.status.${status}.hint`)}
    >
      <span className={`status-dot ${tone}`} aria-hidden="true" />
      <span className="sync-status-label">{t(`sync.status.${status}`)}</span>
    </span>
  );
}

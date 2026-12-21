import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useI18n } from "../i18n";

export type ToastTone = "success" | "info" | "warning" | "error";

export interface ToastInput {
  message: string;
  tone?: ToastTone;
  /** Milliseconds before auto-dismiss; 0 keeps it until dismissed. */
  duration?: number;
  /** Security-relevant messages stay until the user dismisses them. */
  persist?: boolean;
  action?: { label: string; onClick: () => void };
}

interface ToastItem extends ToastInput {
  id: number;
  tone: ToastTone;
}

export interface ToastApi {
  notify: (input: ToastInput) => number;
  dismiss: (id: number) => void;
}

const ToastContext = createContext<ToastApi | null>(null);

const noop: ToastApi = { notify: () => 0, dismiss: () => {} };

const DEFAULT_DURATION: Record<ToastTone, number> = {
  success: 4_000,
  info: 5_000,
  warning: 8_000,
  error: 8_000,
};

const MAX_VISIBLE = 5;

export function ToastProvider({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const counter = useRef(0);
  const timers = useRef(new Map<number, number>());

  const dismiss = useCallback((id: number) => {
    const timer = timers.current.get(id);
    if (timer !== undefined) {
      window.clearTimeout(timer);
      timers.current.delete(id);
    }
    setToasts((current) => current.filter((toast) => toast.id !== id));
  }, []);

  const notify = useCallback(
    (input: ToastInput) => {
      counter.current += 1;
      const id = counter.current;
      const tone = input.tone ?? "info";
      const item: ToastItem = { ...input, id, tone };
      setToasts((current) => [...current, item].slice(-MAX_VISIBLE));
      const duration =
        input.duration ?? (input.persist ? 0 : DEFAULT_DURATION[tone]);
      if (duration > 0) {
        timers.current.set(
          id,
          window.setTimeout(() => dismiss(id), duration),
        );
      }
      return id;
    },
    [dismiss],
  );

  useEffect(() => {
    const pending = timers.current;
    return () => {
      pending.forEach((timer) => window.clearTimeout(timer));
      pending.clear();
    };
  }, []);

  const value = useMemo(() => ({ notify, dismiss }), [notify, dismiss]);

  return (
    <ToastContext.Provider value={value}>
      {children}
      <div className="toast-viewport" aria-live="polite" aria-relevant="additions">
        {toasts.map((toast) => (
          <div
            key={toast.id}
            className={`toast toast-${toast.tone}`}
            role={toast.tone === "error" ? "alert" : "status"}
            data-testid="toast"
          >
            <div className="toast-body">
              <span className="toast-mark" aria-hidden="true">
                {toast.tone === "success"
                  ? "✓"
                  : toast.tone === "warning"
                    ? "!"
                    : toast.tone === "error"
                      ? "×"
                      : "i"}
              </span>
              <span className="toast-message">{toast.message}</span>
            </div>
            <div className="toast-actions">
              {toast.action ? (
                <button
                  type="button"
                  className="toast-action"
                  onClick={() => {
                    toast.action?.onClick();
                    dismiss(toast.id);
                  }}
                >
                  {toast.action.label}
                </button>
              ) : null}
              <button
                type="button"
                className="toast-dismiss"
                aria-label={t("toast.dismiss")}
                onClick={() => dismiss(toast.id)}
              >
                ×
              </button>
            </div>
          </div>
        ))}
      </div>
    </ToastContext.Provider>
  );
}

/** Safe outside a provider (isolated page previews): notifications are dropped. */
export function useToast(): ToastApi {
  return useContext(ToastContext) ?? noop;
}

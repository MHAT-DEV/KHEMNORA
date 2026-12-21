import { useEffect, useId, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useI18n } from "../i18n";

export interface SidePanelProps {
  open: boolean;
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: ReactNode;
  actions?: ReactNode;
  footer?: ReactNode;
  size?: "medium" | "wide";
}

/**
 * Contextual side panel. Unlike a dialog it is not modal: the list behind it
 * stays usable, so inspecting one item never loses the browsing position.
 * Escape closes it and focus returns to the element that opened it.
 */
export function SidePanel({
  open,
  title,
  subtitle,
  onClose,
  children,
  actions,
  footer,
  size = "medium",
}: SidePanelProps) {
  const { t } = useI18n();
  const titleId = useId();
  const panelRef = useRef<HTMLElement>(null);
  const restoreRef = useRef<HTMLElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    restoreRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    panelRef.current?.focus();

    function onKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape") {
        event.stopPropagation();
        closeRef.current();
      }
    }
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      restoreRef.current?.focus?.();
    };
  }, [open]);

  if (!open) return null;

  return createPortal(
    <div className="side-panel-layer">
      <button
        type="button"
        className="side-panel-scrim"
        aria-label={t("common.close")}
        onClick={onClose}
      />
      <aside
        ref={panelRef}
        className={`side-panel side-panel-${size}`}
        role="dialog"
        aria-modal="false"
        aria-labelledby={titleId}
        tabIndex={-1}
      >
        <header className="side-panel-head">
          <div className="side-panel-heading">
            <h2 id={titleId}>{title}</h2>
            {subtitle ? <p className="muted small">{subtitle}</p> : null}
          </div>
          <div className="side-panel-head-actions">
            {actions}
            <button
              type="button"
              className="icon-button"
              aria-label={t("common.close")}
              onClick={onClose}
            >
              ×
            </button>
          </div>
        </header>
        <div className="side-panel-body">{children}</div>
        {footer ? <footer className="side-panel-footer">{footer}</footer> : null}
      </aside>
    </div>,
    document.body,
  );
}

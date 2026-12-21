// Generic anchored popover surface.
//
// Non-modal like an inspector: focuses its first control, closes on Escape or
// an outside click, and returns focus when the panel itself had focus.

import {
  useEffect,
  useRef,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import {
  resolveAnchor,
  surfaceStyle,
  useAnchoredPosition,
  type AnchorInput,
  type Placement,
} from "../anchored";

const FOCUSABLE = [
  "a[href]",
  "button:not([disabled])",
  "textarea:not([disabled])",
  "input:not([disabled])",
  "select:not([disabled])",
  "[tabindex]:not([tabindex='-1'])",
].join(",");

export interface PopoverProps {
  open: boolean;
  anchor: AnchorInput | null;
  onClose: () => void;
  /** Accessible name of the popover. Localize at the call site. */
  label: string;
  placement?: Placement;
  children: ReactNode;
  className?: string;
}

export function Popover({
  open,
  anchor,
  onClose,
  label,
  placement = "bottom-start",
  children,
  className,
}: PopoverProps) {
  const panelRef = useRef<HTMLDivElement>(null);
  const restoreRef = useRef<HTMLElement | null>(null);
  const restoreOnClose = useRef(true);
  const anchorRef = useRef(anchor);
  anchorRef.current = anchor;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const position = useAnchoredPosition(
    open,
    () => resolveAnchor(anchorRef.current),
    panelRef,
    placement,
  );

  useEffect(() => {
    if (!open) return;
    const active = document.activeElement;
    const current = anchorRef.current;
    const anchorElement =
      current && "current" in current ? current.current : null;
    restoreRef.current =
      active instanceof HTMLElement && active !== document.body ? active : anchorElement;
    const panel = panelRef.current;
    const target = panel?.querySelector<HTMLElement>(FOCUSABLE) ?? panel;
    target?.focus();

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      restoreOnClose.current = true;
      onCloseRef.current();
    };
    const onPointerDown = (event: PointerEvent) => {
      const targetNode = event.target as Node;
      if (panel?.contains(targetNode)) return;
      const current = anchorRef.current;
      const anchorElement = current && "current" in current ? current.current : null;
      if (anchorElement?.contains(targetNode)) return;
      // The click decides where focus goes; do not steal it back.
      restoreOnClose.current = false;
      onCloseRef.current();
    };

    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("pointerdown", onPointerDown, true);
      if (restoreOnClose.current) restoreRef.current?.focus?.();
    };
  }, [open]);

  if (!open) return null;

  return createPortal(
    <div
      ref={panelRef}
      role="dialog"
      aria-modal="false"
      aria-label={label}
      tabIndex={-1}
      className={`popover${className ? ` ${className}` : ""}`}
      style={surfaceStyle(position)}
    >
      {children}
    </div>,
    document.body,
  );
}

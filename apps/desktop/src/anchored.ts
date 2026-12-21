// Anchored surface geometry shared by Menu, ContextMenu, Tooltip and Popover.
//
// Placement is computed in CSS pixels (the webview's logical coordinate
// space), so high-DPI and multi-monitor windows need no manual conversion:
// the browser already maps CSS pixels to the current monitor's scale.

import {
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";

export type Placement =
  | "bottom-start"
  | "bottom-end"
  | "top-start"
  | "top-end"
  | "right-start"
  | "left-start";

export type Side = "top" | "bottom" | "left" | "right";

export interface AnchorRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Either an element ref or an explicit rectangle (pointer position). */
export type AnchorInput = { current: HTMLElement | null } | AnchorRect;

export interface SurfaceSize {
  width: number;
  height: number;
}

export interface ViewportSize {
  width: number;
  height: number;
}

export interface SurfacePosition {
  x: number;
  y: number;
  side: Side;
  placement: Placement;
}

export function rectOf(element: Element): AnchorRect {
  const rect = element.getBoundingClientRect();
  return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
}

export function pointAnchor(x: number, y: number): AnchorRect {
  return { x, y, width: 0, height: 0 };
}

export function resolveAnchor(anchor: AnchorInput | null): AnchorRect | null {
  if (!anchor) return null;
  if ("current" in anchor) {
    return anchor.current ? rectOf(anchor.current) : null;
  }
  return anchor;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), Math.max(min, max));
}

function opposite(side: Side): Side {
  switch (side) {
    case "top":
      return "bottom";
    case "bottom":
      return "top";
    case "left":
      return "right";
    case "right":
      return "left";
  }
}

/**
 * Place a floating surface next to an anchor.
 *
 * The preferred side is used when it fits; otherwise the opposite side wins if
 * it fits (or has more room). The surface is then shifted inside the viewport
 * with an 8 px margin, which keeps menus usable on small or scaled displays.
 */
export function placeSurface(
  anchor: AnchorRect,
  surface: SurfaceSize,
  viewport: ViewportSize,
  preferred: Placement = "bottom-start",
  offset = 4,
  margin = 8,
): SurfacePosition {
  const [preferredSide, align = "start"] = preferred.split("-") as [Side, "start" | "end"];
  const room: Record<Side, number> = {
    top: anchor.y - margin,
    bottom: viewport.height - (anchor.y + anchor.height) - margin,
    left: anchor.x - margin,
    right: viewport.width - (anchor.x + anchor.width) - margin,
  };
  const needed = (side: Side) =>
    (side === "top" || side === "bottom" ? surface.height : surface.width) + offset;

  let side = preferredSide;
  if (room[side] < needed(side)) {
    const other = opposite(side);
    if (room[other] >= needed(other) || room[other] > room[side]) side = other;
  }

  let x: number;
  let y: number;
  if (side === "top" || side === "bottom") {
    x = align === "end" ? anchor.x + anchor.width - surface.width : anchor.x;
    y = side === "bottom" ? anchor.y + anchor.height + offset : anchor.y - surface.height - offset;
  } else {
    y = align === "end" ? anchor.y + anchor.height - surface.height : anchor.y;
    x = side === "right" ? anchor.x + anchor.width + offset : anchor.x - surface.width - offset;
  }

  x = clamp(x, margin, viewport.width - surface.width - margin);
  y = clamp(y, margin, viewport.height - surface.height - margin);

  return {
    x: Math.round(x),
    y: Math.round(y),
    side,
    placement: `${side}-${align}` as Placement,
  };
}

/**
 * Track the position of a surface while it is open. Recomputes on window
 * resize, scroll (capture) and surface size changes, so a menu follows its
 * anchor and flips when the window is resized or the display scale changes.
 */
export function useAnchoredPosition(
  open: boolean,
  anchor: AnchorInput | (() => AnchorRect | null) | null,
  surfaceRef: RefObject<HTMLElement | null>,
  preferred: Placement = "bottom-start",
): SurfacePosition | null {
  const [position, setPosition] = useState<SurfacePosition | null>(null);
  const anchorRef = useRef(anchor);
  anchorRef.current = anchor;

  const update = useCallback(() => {
    const surface = surfaceRef.current;
    if (!surface) return;
    const resolved =
      typeof anchorRef.current === "function" ? anchorRef.current() : resolveAnchor(anchorRef.current);
    if (!resolved) return;
    const rect = surface.getBoundingClientRect();
    setPosition(
      placeSurface(
        resolved,
        {
          width: rect.width || surface.offsetWidth,
          height: rect.height || surface.offsetHeight,
        },
        { width: window.innerWidth, height: window.innerHeight },
        preferred,
      ),
    );
  }, [preferred, surfaceRef]);

  useLayoutEffect(() => {
    if (!open) {
      setPosition(null);
      return;
    }
    update();
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    const observer =
      typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => update());
    if (surfaceRef.current) observer?.observe(surfaceRef.current);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
      observer?.disconnect();
    };
  }, [open, update, surfaceRef]);

  return position;
}

/** Inline style for a positioned surface; hidden until measured. */
export function surfaceStyle(position: SurfacePosition | null) {
  return {
    position: "fixed" as const,
    left: position?.x ?? 0,
    top: position?.y ?? 0,
    visibility: position ? ("visible" as const) : ("hidden" as const),
  };
}

// Accessible tooltip for a single trigger element.
//
// The trigger keeps its own handlers; ours run after them. `aria-describedby`
// is added only while the tooltip is visible, and Escape dismisses it.

import {
  Children,
  cloneElement,
  isValidElement,
  useEffect,
  useId,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
  type ReactElement,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import {
  surfaceStyle,
  useAnchoredPosition,
  type AnchorRect,
  type Placement,
} from "../anchored";

interface TriggerProps {
  onMouseEnter?: (event: MouseEvent<HTMLElement>) => void;
  onMouseLeave?: (event: MouseEvent<HTMLElement>) => void;
  onFocus?: (event: FocusEvent<HTMLElement>) => void;
  onBlur?: (event: FocusEvent<HTMLElement>) => void;
  onKeyDown?: (event: KeyboardEvent<HTMLElement>) => void;
  "aria-describedby"?: string;
}

export interface TooltipProps {
  label: string;
  children: ReactElement;
  /** Hover delay in milliseconds; keyboard focus shows immediately. */
  delay?: number;
  placement?: Placement;
}

export function Tooltip({ label, children, delay = 400, placement = "top-start" }: TooltipProps) {
  const id = useId();
  const [anchor, setAnchor] = useState<AnchorRect | null>(null);
  const timer = useRef<number | undefined>(undefined);

  function clearTimer() {
    if (timer.current !== undefined) {
      window.clearTimeout(timer.current);
      timer.current = undefined;
    }
  }

  function schedule(element: HTMLElement, wait: number) {
    clearTimer();
    timer.current = window.setTimeout(() => {
      const rect = element.getBoundingClientRect();
      setAnchor({ x: rect.x, y: rect.y, width: rect.width, height: rect.height });
    }, wait);
  }

  function hide() {
    clearTimer();
    setAnchor(null);
  }

  useEffect(() => clearTimer, []);

  useEffect(() => {
    if (!anchor) return;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") hide();
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => document.removeEventListener("keydown", onKeyDown, true);
  }, [anchor]);

  if (!isValidElement(children)) return <>{children}</>;
  const child = Children.only(children) as ReactElement<TriggerProps>;
  const props = child.props;

  const describedBy =
    [props["aria-describedby"], anchor ? id : null].filter(Boolean).join(" ") || undefined;

  const trigger = cloneElement(child, {
    "aria-describedby": describedBy,
    onMouseEnter: (event: MouseEvent<HTMLElement>) => {
      props.onMouseEnter?.(event);
      schedule(event.currentTarget, delay);
    },
    onMouseLeave: (event: MouseEvent<HTMLElement>) => {
      props.onMouseLeave?.(event);
      hide();
    },
    onFocus: (event: FocusEvent<HTMLElement>) => {
      props.onFocus?.(event);
      schedule(event.currentTarget, 0);
    },
    onBlur: (event: FocusEvent<HTMLElement>) => {
      props.onBlur?.(event);
      hide();
    },
    onKeyDown: (event: KeyboardEvent<HTMLElement>) => {
      props.onKeyDown?.(event);
      if (event.key === "Escape") hide();
    },
  } as TriggerProps);

  return (
    <>
      {trigger}
      {anchor ? (
        <TooltipSurface id={id} anchor={anchor} placement={placement}>
          {label}
        </TooltipSurface>
      ) : null}
    </>
  );
}

function TooltipSurface({
  id,
  anchor,
  placement,
  children,
}: {
  id: string;
  anchor: AnchorRect;
  placement: Placement;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const position = useAnchoredPosition(true, anchor, ref, placement);
  return createPortal(
    <div
      ref={ref}
      id={id}
      role="tooltip"
      className="tooltip"
      style={surfaceStyle(position)}
    >
      {children}
    </div>,
    document.body,
  );
}

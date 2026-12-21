// One motion system for every module.
//
// Durations and curves live in MOTION_PRESETS and are mirrored as CSS custom
// properties (`--motion-*`, `--ease-*`). Components use the tokens or the
// shared classes, never their own timings.
//
// The provider resolves the user preference with the operating system setting
// and writes `data-motion="full|reduced"` on <html>. CSS keys every optional
// animation off that attribute, so a manual choice also overrides the OS.

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";

export type MotionPreference = "system" | "full" | "reduced";

export interface MotionPreset {
  duration: number;
  easing: string;
}

/** Durations in milliseconds, in the order they should be used. */
export const MOTION_PRESETS = {
  /** Immediate feedback: hover, press, focus. */
  fast: { duration: 90, easing: "cubic-bezier(0.3, 0, 0.5, 1)" },
  /** State changes that must feel instant: selection, toggles. */
  responsive: { duration: 150, easing: "cubic-bezier(0.2, 0, 0, 1)" },
  /** Surfaces: dialogs, panels, popovers. */
  smooth: { duration: 220, easing: "cubic-bezier(0.3, 0, 0, 1)" },
  /** Larger spatial changes: drawers, page sections. */
  weighted: { duration: 320, easing: "cubic-bezier(0.2, 0, 0, 1)" },
  /** List and card entrances. */
  entrance: { duration: 180, easing: "cubic-bezier(0.1, 0.9, 0.2, 1)" },
} as const satisfies Record<string, MotionPreset>;

export type MotionPresetName = keyof typeof MOTION_PRESETS;

export const MOTION_STORAGE_KEY = "khemnora.motion";

/** Maximum number of list items that receive a stagger delay. */
export const MAX_STAGGER = 8;

/** Delay for one item, bounded so a long list never animates in bulk. */
export function staggerDelay(index: number): number {
  return Math.min(Math.max(index, 0), MAX_STAGGER) * 18;
}

interface MotionContextValue {
  preference: MotionPreference;
  reduced: boolean;
  setPreference: (preference: MotionPreference) => void;
}

const MotionContext = createContext<MotionContextValue | null>(null);

function isMotionPreference(value: unknown): value is MotionPreference {
  return value === "system" || value === "full" || value === "reduced";
}

export function storedMotion(): MotionPreference {
  try {
    const value = window.localStorage.getItem(MOTION_STORAGE_KEY);
    if (isMotionPreference(value)) return value;
  } catch {
    // Storage can be unavailable; the system setting is the default.
  }
  return "system";
}

function systemPrefersReduced(): boolean {
  if (typeof window === "undefined" || !window.matchMedia) return false;
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function MotionProvider({ children }: { children: ReactNode }) {
  const [preference, setPreferenceState] = useState<MotionPreference>(storedMotion);
  const [systemReduced, setSystemReduced] = useState(systemPrefersReduced);

  useEffect(() => {
    if (!window.matchMedia) return;
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    const onChange = (event: MediaQueryListEvent) => setSystemReduced(event.matches);
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, []);

  const reduced = preference === "reduced" || (preference === "system" && systemReduced);

  useEffect(() => {
    document.documentElement.dataset.motion = reduced ? "reduced" : "full";
  }, [reduced]);

  const setPreference = useCallback((next: MotionPreference) => {
    setPreferenceState(next);
    try {
      window.localStorage.setItem(MOTION_STORAGE_KEY, next);
    } catch {
      // The choice still applies for this session.
    }
  }, []);

  const value = useMemo(
    () => ({ preference, reduced, setPreference }),
    [preference, reduced, setPreference],
  );

  return <MotionContext.Provider value={value}>{children}</MotionContext.Provider>;
}

const fallback: MotionContextValue = {
  preference: "system",
  reduced: false,
  setPreference: () => {},
};

export function useMotion(): MotionContextValue {
  return useContext(MotionContext) ?? fallback;
}

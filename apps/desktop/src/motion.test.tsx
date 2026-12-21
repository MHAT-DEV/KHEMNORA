import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  MAX_STAGGER,
  MOTION_PRESETS,
  MOTION_STORAGE_KEY,
  MotionProvider,
  staggerDelay,
  storedMotion,
  useMotion,
} from "./motion";

function renderMotion() {
  return renderHook(() => useMotion(), { wrapper: MotionProvider });
}

describe("motion preference", () => {
  beforeEach(() => {
    window.localStorage.clear();
    delete document.documentElement.dataset.motion;
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("defaults to the system setting", () => {
    expect(storedMotion()).toBe("system");
    const { result } = renderMotion();
    expect(result.current.preference).toBe("system");
    expect(result.current.reduced).toBe(false);
    expect(document.documentElement.dataset.motion).toBe("full");
  });

  it("reads a stored preference", () => {
    window.localStorage.setItem(MOTION_STORAGE_KEY, "reduced");
    expect(storedMotion()).toBe("reduced");
    const { result } = renderMotion();
    expect(result.current.reduced).toBe(true);
    expect(document.documentElement.dataset.motion).toBe("reduced");
  });

  it("persists changes and updates the document", () => {
    const { result } = renderMotion();
    act(() => result.current.setPreference("reduced"));
    expect(window.localStorage.getItem(MOTION_STORAGE_KEY)).toBe("reduced");
    expect(document.documentElement.dataset.motion).toBe("reduced");
    act(() => result.current.setPreference("full"));
    expect(document.documentElement.dataset.motion).toBe("full");
  });

  it("follows the OS setting in system mode and lets an explicit choice override it", () => {
    vi.spyOn(window, "matchMedia").mockImplementation(
      (query: string) =>
        ({
          matches: query.includes("prefers-reduced-motion"),
          media: query,
          onchange: null,
          addEventListener: () => {},
          removeEventListener: () => {},
          addListener: () => {},
          removeListener: () => {},
          dispatchEvent: () => false,
        }) as MediaQueryList,
    );
    window.localStorage.setItem(MOTION_STORAGE_KEY, "system");
    const { result } = renderMotion();
    expect(result.current.reduced).toBe(true);
    expect(document.documentElement.dataset.motion).toBe("reduced");

    act(() => result.current.setPreference("full"));
    expect(result.current.reduced).toBe(false);
    expect(document.documentElement.dataset.motion).toBe("full");
  });
});

describe("motion presets", () => {
  it("expose distinct short durations and shared curves", () => {
    const durations = Object.values(MOTION_PRESETS).map((preset) => preset.duration);
    expect(new Set(durations).size).toBe(durations.length);
    expect(Math.max(...durations)).toBeLessThanOrEqual(400);
    for (const preset of Object.values(MOTION_PRESETS)) {
      expect(preset.easing).toMatch(/^cubic-bezier\(/);
    }
  });

  it("bounds stagger delays so long lists never animate in bulk", () => {
    expect(staggerDelay(0)).toBe(0);
    expect(staggerDelay(1)).toBe(18);
    expect(staggerDelay(MAX_STAGGER)).toBe(MAX_STAGGER * 18);
    expect(staggerDelay(500)).toBe(MAX_STAGGER * 18);
    expect(staggerDelay(-3)).toBe(0);
  });
});

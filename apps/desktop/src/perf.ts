// Opt-in frame probe for the desktop webview.
//
// Start it from the developer console (`__khemnoraPerf.start()`), exercise a
// transition, then call the returned stop function to get median/p95/max frame
// intervals. This measures the webview's presentation cadence, not GPU
// utilization; see DESKTOP_PERFORMANCE_REPORT.md for the method.

export interface FrameStats {
  samples: number;
  median: number;
  p95: number;
  max: number;
  /** Frames slower than the 60 Hz budget. */
  overBudget: number;
}

/** Nearest-rank percentile over an already sorted ascending array. */
export function percentile(sorted: number[], fraction: number): number {
  if (sorted.length === 0) return 0;
  const clamped = Math.min(Math.max(fraction, 0), 1);
  const index = Math.min(
    sorted.length - 1,
    Math.max(0, Math.ceil(clamped * sorted.length) - 1),
  );
  return sorted[index];
}

export function summarizeFrames(
  durations: number[],
  budget = 1000 / 60,
): FrameStats {
  const values = durations
    .filter((value) => Number.isFinite(value) && value >= 0)
    .sort((a, b) => a - b);
  return {
    samples: values.length,
    median: percentile(values, 0.5),
    p95: percentile(values, 0.95),
    max: values.length ? values[values.length - 1] : 0,
    overBudget: values.filter((value) => value > budget).length,
  };
}

/**
 * Record animation frame intervals until the returned function is called.
 * Samples are capped so a forgotten probe cannot grow without bound.
 */
export function startFrameProbe(maxSamples = 5000): () => FrameStats {
  const durations: number[] = [];
  let last: number | null = null;
  let handle = 0;
  let running = true;

  const tick = (time: number) => {
    if (!running) return;
    if (last !== null && durations.length < maxSamples) {
      durations.push(time - last);
    }
    last = time;
    handle = requestAnimationFrame(tick);
  };
  handle = requestAnimationFrame(tick);

  return () => {
    running = false;
    cancelAnimationFrame(handle);
    return summarizeFrames(durations);
  };
}

declare global {
  interface Window {
    __khemnoraPerf?: { start: typeof startFrameProbe };
  }
}

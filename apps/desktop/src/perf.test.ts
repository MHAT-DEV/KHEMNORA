import { afterEach, describe, expect, it, vi } from "vitest";
import { percentile, startFrameProbe, summarizeFrames } from "./perf";

describe("summarizeFrames", () => {
  it("reports median, p95, max and over-budget frames", () => {
    const stats = summarizeFrames([10, 16, 20, 40, 5]);
    expect(stats.samples).toBe(5);
    expect(stats.median).toBe(16);
    expect(stats.p95).toBe(40);
    expect(stats.max).toBe(40);
    expect(stats.overBudget).toBe(2);
  });

  it("ignores invalid samples and handles an empty run", () => {
    expect(summarizeFrames([Number.NaN, -4, 12])).toMatchObject({
      samples: 1,
      median: 12,
      max: 12,
    });
    expect(summarizeFrames([])).toEqual({
      samples: 0,
      median: 0,
      p95: 0,
      max: 0,
      overBudget: 0,
    });
  });

  it("uses nearest-rank percentiles", () => {
    expect(percentile([1, 2, 3, 4, 5], 0.5)).toBe(3);
    expect(percentile([1, 2, 3, 4, 5], 0.95)).toBe(5);
    expect(percentile([], 0.5)).toBe(0);
  });
});

describe("startFrameProbe", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("records frame intervals until stopped", () => {
    const queue: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      queue.push(callback);
      return queue.length;
    });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());

    const stop = startFrameProbe();
    queue.shift()?.(100);
    queue.shift()?.(116);
    queue.shift()?.(150);
    const stats = stop();
    expect(stats.samples).toBe(2);
    expect(stats.median).toBe(16);
    expect(stats.max).toBe(34);
  });
});

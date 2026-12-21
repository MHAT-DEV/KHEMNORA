import { describe, expect, it } from "vitest";
import { placeSurface, pointAnchor, rectOf, resolveAnchor } from "./anchored";

const viewport = { width: 1024, height: 768 };
const surface = { width: 200, height: 120 };
const anchor = { x: 100, y: 100, width: 80, height: 32 };

describe("placeSurface", () => {
  it("keeps the preferred side when it fits", () => {
    const position = placeSurface(anchor, surface, viewport, "bottom-start");
    expect(position).toMatchObject({ x: 100, y: 136, side: "bottom", placement: "bottom-start" });
  });

  it("flips above when there is no room below", () => {
    const low = { x: 100, y: 700, width: 80, height: 32 };
    const position = placeSurface(low, surface, viewport, "bottom-start");
    expect(position.side).toBe("top");
    expect(position.y).toBe(700 - 120 - 4);
  });

  it("aligns the end edge for bottom-end", () => {
    const position = placeSurface({ ...anchor, x: 300 }, surface, viewport, "bottom-end");
    expect(position.x).toBe(300 + 80 - 200);
  });

  it("shifts inside the right edge", () => {
    const nearEdge = { x: 1000, y: 100, width: 20, height: 20 };
    const position = placeSurface(nearEdge, surface, viewport, "bottom-start");
    expect(position.x).toBe(1024 - 200 - 8);
  });

  it("clamps to the margin when the viewport is smaller than the surface", () => {
    const position = placeSurface(anchor, { width: 2000, height: 2000 }, viewport);
    expect(position.x).toBe(8);
    expect(position.y).toBe(8);
  });

  it("places a right-side surface and flips to the left when needed", () => {
    const right = placeSurface(anchor, surface, viewport, "right-start");
    expect(right.side).toBe("right");
    expect(right.x).toBe(184);

    const nearEdge = { x: 900, y: 100, width: 20, height: 20 };
    expect(placeSurface(nearEdge, surface, viewport, "right-start").side).toBe("left");
  });

  it("handles negative coordinates from a left/top monitor", () => {
    const negative = { x: -1800, y: 100, width: 80, height: 32 };
    const position = placeSurface(negative, surface, viewport, "bottom-start");
    expect(position.x).toBe(8);
    expect(position.y).toBe(136);
  });
});

describe("anchor helpers", () => {
  it("resolves an element ref, a point and a missing ref", () => {
    const element = document.createElement("div");
    element.getBoundingClientRect = () =>
      ({ x: 4, y: 5, width: 6, height: 7 }) as DOMRect;
    expect(resolveAnchor({ current: element })).toEqual({ x: 4, y: 5, width: 6, height: 7 });
    expect(resolveAnchor({ current: null })).toBeNull();
    expect(resolveAnchor(pointAnchor(10, 20))).toEqual({ x: 10, y: 20, width: 0, height: 0 });
    expect(rectOf(element)).toEqual({ x: 4, y: 5, width: 6, height: 7 });
  });
});

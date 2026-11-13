// The board's camera moves iOS's Kit makes: reading a window, double tap, and the animation.
import { describe, expect, test } from "vitest";
import { MAX_ZOOM, READING_MARGIN, atMostZoom, between, reading, toBoard, zoomedBy } from "./canvas";

describe("reading a window", () => {
  test("a wide window fills the area less its margins, centred, its top at the top when it is tall", () => {
    const view = reading({ x: 100, y: 200, w: 640, h: 2000 }, { x: 0, y: 0, w: 390, h: 600 });
    expect(view.zoom).toBeCloseTo((390 - 2 * READING_MARGIN) / 640);
    // Centred across.
    expect(100 * view.zoom + view.x + (640 * view.zoom) / 2).toBeCloseTo(195);
    // Its top at the top margin.
    expect(200 * view.zoom + view.y).toBeCloseTo(READING_MARGIN);
  });
  test("on a wide screen it reads at its own size, centred down when it fits", () => {
    const view = reading({ x: 0, y: 0, w: 640, h: 400 }, { x: 0, y: 0, w: 1600, h: 900 });
    expect(view.zoom).toBe(1);
    expect(view.y + 200).toBeCloseTo(450);
    expect(view.x + 320).toBeCloseTo(800);
  });
});

describe("double tap", () => {
  test("twice as close with the point under the finger kept, clamped at the closest", () => {
    const view = { x: 10, y: 20, zoom: 0.5 };
    const at = { x: 200, y: 300 };
    const kept = toBoard(view, at);
    const next = zoomedBy(view, 2, kept, at);
    expect(next.zoom).toBe(1);
    expect(toBoard(next, at).x).toBeCloseTo(kept.x);
    expect(toBoard(next, at).y).toBeCloseTo(kept.y);
    expect(zoomedBy({ x: 0, y: 0, zoom: 1.5 }, 2, kept, at).zoom).toBe(MAX_ZOOM);
    expect(atMostZoom({ x: 0, y: 0, zoom: MAX_ZOOM })).toBe(true);
    expect(atMostZoom({ x: 0, y: 0, zoom: 1.9 })).toBe(false);
  });
});

describe("animated moves", () => {
  test("go from one view to the other, the anchor's board point on a straight course", () => {
    const from = { x: 0, y: 0, zoom: 1 };
    const to = { x: -400, y: -100, zoom: 2 };
    const anchor = { x: 100, y: 100 };
    expect(between(from, to, anchor, 0)).toEqual(from);
    expect(between(from, to, anchor, 1)).toEqual(to);
    const mid = between(from, to, anchor, 0.5);
    expect(mid.zoom).toBeCloseTo(Math.SQRT2);
    const a = toBoard(from, anchor);
    const b = toBoard(to, anchor);
    expect(toBoard(mid, anchor).x).toBeCloseTo((a.x + b.x) / 2);
  });
});


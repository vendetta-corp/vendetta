import { describe, expect, test } from "vitest";
import { DECELERATION, MAX_SPEED, MIN_SPEED, SPAN_MS, STOP_SPEED, type Sample, glide, glideOffset, glideSpeed, keep, velocity } from "./inertia";

/** A pan moving steadily at (vx, vy) pixels per millisecond, a point every `step` milliseconds from `from` to `to`. */
function steady(vx: number, vy: number, from: number, to: number, step = 16): Sample[] {
  let samples: Sample[] = [];
  for (let t = from; t <= to; t += step) samples = keep(samples, { t, x: vx * (t - from), y: vy * (t - from) });
  return samples;
}

describe("a pan's speed when let go", () => {
  test("keeps only the last moments of the pan", () => {
    const samples = steady(1, 0, 0, 1000);
    expect(samples.length).toBeGreaterThan(2);
    expect(samples[0].t).toBeGreaterThanOrEqual(samples.at(-1)!.t - SPAN_MS);
  });

  test("is how fast and which way it was moving", () => {
    const v = velocity(steady(1.5, -0.5, 0, 400));
    expect(v.x).toBeCloseTo(1.5, 6);
    expect(v.y).toBeCloseTo(-0.5, 6);
  });

  test("follows where it went last, not where it started", () => {
    let samples = steady(-2, 0, 0, 400);
    const turn = samples.at(-1)!;
    for (let t = turn.t + 16; t <= turn.t + 300; t += 16) samples = keep(samples, { t, x: turn.x, y: turn.y + 1 * (t - turn.t) });
    const v = velocity(samples);
    expect(v.x).toBeCloseTo(0, 6);
    expect(v.y).toBeCloseTo(1, 6);
  });

  test("is nothing when held still before it is let go, or with a single point", () => {
    const samples = steady(2, 2, 0, 300);
    const last = samples.at(-1)!;
    expect(velocity(keep(samples, { ...last, t: last.t + SPAN_MS + 20 }))).toEqual({ x: 0, y: 0 });
    expect(velocity([{ t: 5, x: 3, y: 4 }])).toEqual({ x: 0, y: 0 });
    expect(velocity([])).toEqual({ x: 0, y: 0 });
    // Points at the same instant give no speed rather than an infinite one.
    expect(velocity([{ t: 5, x: 0, y: 0 }, { t: 5, x: 40, y: 0 }])).toEqual({ x: 0, y: 0 });
  });

  test("slows when the pan paused a little before it was let go", () => {
    const samples = steady(1, 0, 0, 300);
    const last = samples.at(-1)!;
    const v = velocity(keep(samples, { ...last, t: last.t + 50 }));
    expect(v.x).toBeGreaterThan(0);
    expect(v.x).toBeLessThan(0.6);
  });
});

describe("a glide", () => {
  test("starts at the speed it was let go and slows by the same share every millisecond, as on iOS", () => {
    const g = glide({ x: 1, y: 0 })!;
    expect(g.rate).toBe(DECELERATION);
    expect(glideSpeed(g, 0)).toBeCloseTo(1, 9);
    expect(glideSpeed(g, 100)).toBeCloseTo(DECELERATION ** 100, 9);
    expect(glideSpeed(g, 200) / glideSpeed(g, 100)).toBeCloseTo(glideSpeed(g, 100) / glideSpeed(g, 0), 9);
    // Its offset grows at that speed.
    const d = (t: number) => glideOffset(g, t).x;
    expect((d(100.001) - d(99.999)) / 0.002).toBeCloseTo(glideSpeed(g, 100), 4);
  });

  test("goes on the way it was let go, ever slower, and stops where it ends", () => {
    const g = glide({ x: -1.2, y: 0.9 })!;
    let last = glideOffset(g, 0);
    expect(Math.hypot(last.x, last.y)).toBe(0);
    let lastStep = Infinity;
    for (let t = 16; t < g.duration; t += 16) {
      const now = glideOffset(g, t);
      const step = Math.hypot(now.x - last.x, now.y - last.y);
      expect(now.x).toBeLessThan(last.x);
      expect(now.y).toBeGreaterThan(last.y);
      expect(step).toBeLessThan(lastStep);
      lastStep = step;
      last = now;
    }
    const end = glideOffset(g, g.duration);
    expect(glideOffset(g, g.duration + 5000)).toEqual(end);
    expect(glideSpeed(g, g.duration)).toBe(0);
    // About half a second's travel at its first speed, as a flick on iOS glides.
    expect(Math.hypot(end.x, end.y)).toBeGreaterThan(1.5 * 450);
    expect(Math.hypot(end.x, end.y)).toBeLessThan(1.5 * 500);
    // It ends barely moving: under a pixel each frame.
    expect(glideSpeed(g, g.duration - 1)).toBeLessThan(STOP_SPEED * 1.01);
    // And a frame before its start is still where it started.
    expect(glideOffset(g, -8)).toEqual(glideOffset(g, 0));
  });

  test("lasts longer and goes further the faster it was let go", () => {
    const slow = glide({ x: 0.5, y: 0 })!;
    const fast = glide({ x: 2, y: 0 })!;
    expect(fast.duration).toBeGreaterThan(slow.duration);
    expect(glideOffset(fast, fast.duration).x).toBeGreaterThan(3.5 * glideOffset(slow, slow.duration).x);
    expect(fast.duration).toBeLessThan(3000);
  });

  test("does not start from a pan let go slowly or held still", () => {
    expect(glide({ x: 0, y: 0 })).toBeUndefined();
    expect(glide({ x: MIN_SPEED * 0.9, y: 0 })).toBeUndefined();
    expect(glide({ x: Number.NaN, y: 0 })).toBeUndefined();
    expect(glide({ x: MIN_SPEED, y: 0 })).toBeDefined();
  });

  test("starts no faster than its limit, keeping its direction", () => {
    const g = glide({ x: 30, y: 40 })!;
    expect(Math.hypot(g.velocity.x, g.velocity.y)).toBeCloseTo(MAX_SPEED, 9);
    expect(g.velocity.x / g.velocity.y).toBeCloseTo(0.75, 9);
  });
});

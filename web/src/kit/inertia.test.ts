import { describe, expect, test } from "vitest";
import { SPAN_MS, type Sample, keep, velocity } from "./inertia";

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

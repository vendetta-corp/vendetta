// A pan let go while moving glides on and slows down, as a scroll view does on
// iOS: its speed falls by the same share every millisecond. The shared kit
// makes the glide; here are the pan's samples and its speed when let go.

import type { Point, Rect, Size, View } from "./canvas";
import * as kit from "./rust";

/** How much of its speed a glide keeps each millisecond: iOS scroll views' normal deceleration. */
export const DECELERATION = 0.998;
/** A press during a glide faster than this, in pixels per millisecond, only catches it. */
export const MIN_SPEED = 0.1;
/** How far back from its newest point a pan's speed is measured. */
export const SPAN_MS = 100;

/** Where a pan was, in pixels from where it started, at a time in milliseconds. */
export type Sample = { t: number; x: number; y: number };

/** A pan's points worth keeping once it reaches `next`: those of the last `SPAN_MS`. */
export function keep(samples: readonly Sample[], next: Sample): Sample[] {
  return [...samples.filter((s) => s.t >= next.t - SPAN_MS && s.t <= next.t), next];
}

/**
 * How fast a pan was going when let go, in pixels per millisecond: the best
 * line through its last points. A pan held still before it is let go has only
 * the release left among them, and does not move.
 */
export function velocity(samples: readonly Sample[]): Point {
  if (samples.length < 2) return { x: 0, y: 0 };
  const n = samples.length;
  const mean = samples.reduce((m, s) => ({ t: m.t + s.t / n, x: m.x + s.x / n, y: m.y + s.y / n }), { t: 0, x: 0, y: 0 });
  let tt = 0;
  let tx = 0;
  let ty = 0;
  for (const s of samples) {
    const dt = s.t - mean.t;
    tt += dt * dt;
    tx += dt * (s.x - mean.x);
    ty += dt * (s.y - mean.y);
  }
  return tt > 0 ? { x: tx / tt, y: ty / tt } : { x: 0, y: 0 };
}

/**
 * A glide, as the shared kit (and iOS) makes it: it keeps the pan's velocity
 * and slows as a scroll view does, each direction on its own, and stops before
 * the board's content leaves the view. `velocity` is in pixels per second and
 * `duration` in seconds.
 */
export type Glide = { velocity: Point; duration: number };

/**
 * The glide of a pan let go at `at` (pixels per millisecond) with `view`
 * showing `content` (board pixels) in `viewport`, unless it would not move.
 */
export function glide(at: Point, view: View, content: Rect | undefined, viewport: Size): Glide | undefined {
  const box = content ? new Float64Array([content.x, content.y, content.w, content.h]) : new Float64Array();
  const [vx, vy, duration] = kit.canvasGlide(at.x * 1000, at.y * 1000, new Float64Array([view.x, view.y, view.zoom]), box, viewport.w, viewport.h);
  return duration === undefined ? undefined : { velocity: { x: vx, y: vy }, duration };
}

/** How far a glide has gone `t` milliseconds in; it stays where it ends. */
export function glideOffset(g: Glide, t: number): Point {
  const [x, y] = kit.canvasGlideTravel(g.velocity.x, g.velocity.y, t / 1000);
  return { x, y };
}

/** How fast a glide is going `t` milliseconds in, in pixels per millisecond; nothing once it ends. */
export function glideSpeed(g: Glide, t: number): number {
  if (t >= g.duration * 1000) return 0;
  return (Math.hypot(g.velocity.x, g.velocity.y) / 1000) * DECELERATION ** Math.max(0, t);
}

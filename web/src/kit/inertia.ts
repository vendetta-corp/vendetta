// A pan let go while moving glides on and slows down, as a scroll view does on
// iOS: its speed falls by the same share every millisecond.

import type { Point } from "./canvas";

/** How much of its speed a glide keeps each millisecond: iOS scroll views' normal deceleration. */
export const DECELERATION = 0.998;
/** Let go slower than this, in pixels per millisecond, a pan just stops. */
export const MIN_SPEED = 0.1;
/** The fastest a glide starts, so one odd timestamp cannot fling the board away. */
export const MAX_SPEED = 8;
/** A glide ends once it is slower than this: a pixel every three frames. */
export const STOP_SPEED = 0.02;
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

/** A glide: how fast it starts, how fast it slows, and how long it lasts. */
export type Glide = { velocity: Point; rate: number; duration: number };

/** The glide of a pan let go at this velocity, unless it was too slow to make one. */
export function glide(at: Point, rate = DECELERATION): Glide | undefined {
  const speed = Math.hypot(at.x, at.y);
  if (!(speed >= MIN_SPEED)) return undefined;
  const scale = Math.min(1, MAX_SPEED / speed);
  return {
    velocity: { x: at.x * scale, y: at.y * scale },
    rate,
    duration: Math.log(STOP_SPEED / (speed * scale)) / Math.log(rate),
  };
}

/** How far a glide has gone `t` milliseconds in; it stays where it ends. */
export function glideOffset(g: Glide, t: number): Point {
  const time = Math.min(Math.max(0, t), g.duration);
  const k = (g.rate ** time - 1) / Math.log(g.rate);
  return { x: g.velocity.x * k, y: g.velocity.y * k };
}

/** How fast a glide is going `t` milliseconds in, in pixels per millisecond; nothing once it ends. */
export function glideSpeed(g: Glide, t: number): number {
  if (t >= g.duration) return 0;
  return Math.hypot(g.velocity.x, g.velocity.y) * g.rate ** Math.max(0, t);
}

/** How much of the view the content keeps filling, across and down, as a glide carries it toward an edge (iOS's `CanvasGlide.kept`). */
export const GLIDE_KEPT = 0.5;

/**
 * How far the view may move each way before the content (`shown`, in viewport
 * pixels) fills less than `GLIDE_KEPT` of the viewport across or down, or, when
 * it is smaller than that, before any of it leaves the view: iOS's `CanvasGlide.room`.
 */
export function glideRoom(shown: { x: number; y: number; w: number; h: number }, viewport: { w: number; h: number }): { left: number; right: number; up: number; down: number } {
  const across = Math.min(shown.w, viewport.w * GLIDE_KEPT);
  const down = Math.min(shown.h, viewport.h * GLIDE_KEPT);
  return {
    left: Math.max(0, shown.x + shown.w - across),
    right: Math.max(0, viewport.w - across - shown.x),
    up: Math.max(0, shown.y + shown.h - down),
    down: Math.max(0, viewport.h - down - shown.y),
  };
}

/**
 * A velocity (pixels per millisecond) slowed so the glide it starts stops
 * before the content leaves the view, each direction on its own, as iOS does:
 * a glide from speed `v` goes at most `v / -ln(rate)`.
 */
export function boundedVelocity(at: Point, room: { left: number; right: number; up: number; down: number }, rate = DECELERATION): Point {
  const decay = -Math.log(rate);
  const cap = (v: number, space: number) => Math.sign(v) * Math.min(Math.abs(v), Math.max(0, space) * decay + STOP_SPEED);
  return { x: cap(at.x, at.x > 0 ? room.right : room.left), y: cap(at.y, at.y > 0 ? room.down : room.up) };
}

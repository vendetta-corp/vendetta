// What a finger's drag means on a phone, as the iOS app reads it: a swipe
// across a message replies, a swipe across a row shows its actions, a pull at
// the top of a list refreshes it, and a swipe across the calendar changes the day.

/** A message replies once dragged this far right (iOS `MessageRow`'s 60 pt). */
export const REPLY_DISTANCE = 60;
/** And stays a reply only while it has gone less than this far up or down. */
export const REPLY_DRIFT = 40;

/** Whether a drag let go this far from where it started replies. */
export function replies(dx: number, dy: number): boolean {
  return dx > REPLY_DISTANCE && Math.abs(dy) < REPLY_DRIFT;
}

/** How far a message follows the finger toward a reply: a little past the point it replies, then hardly at all. */
export function replyOffset(dx: number): number {
  if (dx <= 0) return 0;
  const limit = REPLY_DISTANCE + 12;
  return dx <= limit ? dx : limit + (dx - limit) * 0.15;
}

/** Each swipe action's width beneath a row. */
export const ACTION_WIDTH = 72;
/** A row swiped past this share of its width runs the edge's first action, as a full swipe does on iOS. */
export const FULL_SWIPE = 0.6;
/** A flick this fast (px/ms) opens or closes the actions however far it went. */
export const FLICK = 0.4;

export type Edge = "leading" | "trailing";

/** The edge whose actions a row moved this way shows: right shows the leading ones. */
export function edgeOf(offset: number): Edge | undefined {
  return offset > 0 ? "leading" : offset < 0 ? "trailing" : undefined;
}

/**
 * Where a row sits while dragged from `start` by `dx`: it follows the finger
 * toward an edge with actions and resists past them where a full swipe is not
 * allowed; it never moves toward an edge without any.
 */
export function swipeOffset(start: number, dx: number, leading: number, trailing: number, full: { leading: boolean; trailing: boolean }): number {
  const raw = start + dx;
  const count = raw > 0 ? leading : trailing;
  if (!count || raw === 0) return 0;
  const open = count * ACTION_WIDTH;
  const sign = Math.sign(raw);
  const past = Math.abs(raw) - open;
  if (past <= 0 || full[raw > 0 ? "leading" : "trailing"]) return raw;
  return sign * (open + rubber(past));
}

/** A drag past where something stops, slowed: it gives a little, never much. */
export function rubber(past: number, limit = 40): number {
  return limit * (1 - 1 / (past / limit + 1));
}

/** Whether a row at this offset, `width` wide, would run its first action when let go. */
export function armed(offset: number, width: number, count: number, full: boolean): boolean {
  return full && count > 0 && Math.abs(offset) > Math.max(width * FULL_SWIPE, count * ACTION_WIDTH + 40);
}

/** What a row does when let go: run its edge's first action, rest open on its actions, or close. */
export type Settle = { kind: "run"; edge: Edge } | { kind: "open"; offset: number } | { kind: "close" };

/** How a row let go at `offset`, moving at `speed` px/ms (positive rightward), settles. */
export function settle(offset: number, speed: number, width: number, leading: number, trailing: number, full: { leading: boolean; trailing: boolean }): Settle {
  const edge = edgeOf(offset);
  if (!edge) return { kind: "close" };
  const count = edge === "leading" ? leading : trailing;
  if (!count) return { kind: "close" };
  if (armed(offset, width, count, full[edge])) return { kind: "run", edge };
  const sign = edge === "leading" ? 1 : -1;
  const open = count * ACTION_WIDTH;
  // A flick back toward the middle closes; one outward opens.
  if (Math.abs(speed) >= FLICK) return Math.sign(speed) === sign ? { kind: "open", offset: sign * open } : { kind: "close" };
  return Math.abs(offset) >= open / 2 ? { kind: "open", offset: sign * open } : { kind: "close" };
}

/** A pull past this, as shown, refreshes when let go. */
export const PULL_TRIGGER = 64;
/** Where the indicator rests while the refresh runs. */
export const PULL_REST = 48;
/** The shortest a refresh shows, so a quick one is still seen (iOS waits 0.6 s). */
export const PULL_MIN_MS = 600;

/** How far the list shows pulled down for a finger this far down: half, and resisting past the trigger. */
export function pullDistance(dy: number): number {
  if (dy <= 0) return 0;
  const half = dy / 2;
  return half <= PULL_TRIGGER ? half : PULL_TRIGGER + rubber(half - PULL_TRIGGER, 48);
}

/** How far past a chat's end a pull up refreshes it, as iOS's 100 pt. */
export const PULL_UP_TRIGGER = 100;

/** How far a chat shows pulled up past its end for a finger this far up: half, resisting past the trigger. */
export function pullUpDistance(dy: number): number {
  if (dy <= 0) return 0;
  const half = dy / 2;
  return half <= PULL_UP_TRIGGER ? half : PULL_UP_TRIGGER + rubber(half - PULL_UP_TRIGGER, 40);
}

/** A calendar swipe goes at least this far (iOS's 40 pt). */
export const DAY_SWIPE = 40;

/** The days a swipe across the calendar moves: the next for a swipe left, the previous for one right, none for a mostly vertical one. */
export function daySwipe(dx: number, dy: number): -1 | 0 | 1 {
  if (Math.hypot(dx, dy) < DAY_SWIPE || Math.abs(dx) <= Math.abs(dy) * 2) return 0;
  return dx < 0 ? 1 : -1;
}

/** A list with one item moved from `from` to `to`, the index it ends at. */
export function moved<T>(list: readonly T[], from: number, to: number): T[] {
  const next = list.slice();
  if (from < 0 || from >= next.length) return next;
  const [item] = next.splice(from, 1);
  next.splice(Math.max(0, Math.min(to, next.length)), 0, item);
  return next;
}

/** The index an item dragged to `y` takes among rows whose middles are `middles`, in order, the dragged one's own included. */
export function slotAt(y: number, middles: readonly number[], from: number): number {
  let to = 0;
  middles.forEach((middle, index) => {
    if (index !== from && y > middle) to++;
  });
  return to;
}

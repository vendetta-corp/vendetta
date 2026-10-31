// Following a press from pointer down to up: a click, a drag, or a hold.
import type { Point } from "../kit/canvas";
import { HOLD_MS, type PressState, afterMove, afterTime, slop } from "../kit/press";

export interface PressHandlers {
  /** The press has wandered: it is a drag, this far from where it started. */
  move?: (dx: number, dy: number, event: PointerEvent) => void;
  /** Let go, or taken by the browser (`pointercancel`), after `moved` or not; never after a hold. */
  end?: (dx: number, dy: number, moved: boolean, event: PointerEvent) => void;
  /** Held still for half a second, at the point it went down. */
  hold?: (at: Point) => void;
}

/**
 * Follows a press until it is let go. Moving a few pixels makes it a drag; with
 * `hold`, staying put for half a second makes it a hold instead, which ends it
 * there: it then never drags, and its click and double click are swallowed.
 */
export function press(event: React.PointerEvent, { move, end, hold }: PressHandlers) {
  const start = { x: event.clientX, y: event.clientY };
  const id = event.pointerId;
  const tolerance = slop(event.pointerType);
  let state: PressState = "down";
  const timer = hold
    ? setTimeout(() => {
        state = afterTime(state, HOLD_MS);
        if (state === "held") hold(start);
      }, HOLD_MS)
    : undefined;
  const onMove = (e: PointerEvent) => {
    if (e.pointerId !== id || state === "held") return;
    const dx = e.clientX - start.x;
    const dy = e.clientY - start.y;
    state = afterMove(state, dx, dy, tolerance);
    if (state !== "moving") return;
    clearTimeout(timer);
    move?.(dx, dy, e);
  };
  const onUp = (e: PointerEvent) => {
    if (e.pointerId !== id) return;
    clearTimeout(timer);
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onUp);
    if (state === "held") swallowClicks();
    else end?.(e.clientX - start.x, e.clientY - start.y, state === "moving", e);
  };
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onUp);
}

/** The click and double click a held press makes when let go, so it neither follows a link nor opens anything. */
function swallowClicks() {
  const swallow = (event: Event) => {
    event.stopPropagation();
    event.preventDefault();
  };
  const stop = () => {
    clearTimeout(timer);
    window.removeEventListener("click", swallow, true);
    window.removeEventListener("dblclick", swallow, true);
    window.removeEventListener("pointerdown", stop, true);
  };
  window.addEventListener("click", swallow, true);
  window.addEventListener("dblclick", swallow, true);
  // The next press is the owner's own, and so is anything later.
  window.addEventListener("pointerdown", stop, true);
  const timer = setTimeout(stop, 400);
}

/** Opens a menu on a press held on this element, not on its buttons. */
export function holdFor(open: (at: Point) => void) {
  return (event: React.PointerEvent) => {
    if (event.button !== 0 || !event.currentTarget.contains(event.target as Node) || (event.target as HTMLElement).closest("button, input, textarea")) return;
    press(event, { hold: open });
  };
}

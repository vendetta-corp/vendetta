// A press of a mouse, finger, or pen: a click, a drag once it wanders, or a
// hold once it stays put long enough, which opens a context menu.

/** A point on screen, in pixels. */
export interface Point {
  x: number;
  y: number;
}

/** How long a press stays put before it is a hold. */
export const HOLD_MS = 500;

/** How far a press may wander and still be a click or a hold: a finger shakes more than a mouse. */
export function slop(pointerType: string): number {
  return pointerType === "touch" ? 10 : 4;
}

/** A press still down where it started, wandered into a drag, or held. */
export type PressState = "down" | "moving" | "held";

/** A press once its pointer is this far from where it went down; a drag or a hold stays one. */
export function afterMove(state: PressState, dx: number, dy: number, tolerance: number): PressState {
  return state === "down" && Math.hypot(dx, dy) >= tolerance ? "moving" : state;
}

/** A press once it has been down this long. */
export function afterTime(state: PressState, ms: number): PressState {
  return state === "down" && ms >= HOLD_MS ? "held" : state;
}

/** Whether a key opens the context menu, as the menu key and Shift+F10 do. */
export function menuKey(event: { key: string; shiftKey: boolean; ctrlKey: boolean; altKey: boolean; metaKey: boolean }): boolean {
  if (event.ctrlKey || event.altKey || event.metaKey) return false;
  return event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey);
}

/** Menus are about this wide. */
export const MENU_WIDTH = 220;

/** Where a menu opened from a button goes: just below it, ending near its right edge. */
export function belowButton(rect: { right: number; bottom: number }): Point {
  return { x: rect.right - MENU_WIDTH, y: rect.bottom + 6 };
}

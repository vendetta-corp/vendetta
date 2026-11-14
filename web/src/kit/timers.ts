// Agents' timers: a countdown to an alert, as a message the server edits when
// it rings or is cancelled.
import { timerClock, timerElapsed, timerRemaining } from "./rust";
import type * as Wire from "./wire";

export type TimerState = Wire.TimerState;

export interface Timer {
  /** The alert's ID, which cancelling names. */
  id: string;
  endsMs: number;
  state: TimerState;
}

const STATES: TimerState[] = ["running", "done", "cancelled"];

export function parseTimer(value: unknown): Timer | undefined {
  if (!value || typeof value !== "object") return undefined;
  const fields = value as Record<string, unknown>;
  const id = typeof fields.id === "string" ? fields.id : undefined;
  const endsMs = typeof fields.ends_ms === "number" && Number.isFinite(fields.ends_ms) ? fields.ends_ms : undefined;
  const state = STATES.includes(fields.state as TimerState) ? (fields.state as TimerState) : undefined;
  return id && endsMs !== undefined && state ? { id, endsMs, state } : undefined;
}

/** Whole seconds left, rounded up, so it reads 0:01 until the very end. */
export function secondsLeft(timer: Timer, now: number): number {
  return timerRemaining(timer.endsMs, now);
}

/** `m:ss`, or `h:mm:ss` from an hour on. */
export function countdown(seconds: number): string {
  return timerClock(Math.floor(seconds));
}

/** How much of the countdown has passed, from 0 to 1, since `startedMs`, when the agent set it. */
export function elapsed(timer: Timer, startedMs: number, now: number): number {
  return timerElapsed(timer.endsMs, now, startedMs);
}

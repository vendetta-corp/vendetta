// Agents' timers: a countdown to an alert, as a message the server edits when
// it rings or is cancelled.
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
  return Math.max(0, Math.ceil((timer.endsMs - now) / 1000));
}

/** `m:ss`, or `h:mm:ss` from an hour on. */
export function countdown(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const hours = Math.floor(s / 3600);
  const minutes = Math.floor((s % 3600) / 60);
  const rest = String(s % 60).padStart(2, "0");
  return hours ? `${hours}:${String(minutes).padStart(2, "0")}:${rest}` : `${minutes}:${rest}`;
}

/** How much of the countdown has passed, from 0 to 1, since `startedMs`, when the agent set it. */
export function elapsed(timer: Timer, startedMs: number, now: number): number {
  const total = timer.endsMs - startedMs;
  if (total <= 0) return 1;
  return Math.min(1, Math.max(0, (now - startedMs) / total));
}

/** A timer that has not rung: it counts neither as unread nor as news. */
export function isQuiet(timer: Timer | undefined): boolean {
  return !!timer && timer.state !== "done";
}

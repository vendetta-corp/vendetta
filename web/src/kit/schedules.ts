// Native Muxscope schedules, their runs, and the scheduler's five-field cron.
import { arr, bool, num, obj, str } from "./models";
import { parseInstant, zonedInstant, zonedParts, validZone } from "./time";

/** How an occurrence ended. A sent prompt is not the agent finishing the work. */
export type RunStatus = "succeeded" | "submitted" | "suppressed" | "failed" | "uncertain" | string;

export function runLabel(status: RunStatus): string {
  switch (status) {
    case "succeeded":
    case "submitted":
      return "Prompt sent";
    case "suppressed":
      return "Skipped";
    case "failed":
      return "Failed";
    case "uncertain":
      return "Outcome unknown";
    default:
      return status ? status[0].toUpperCase() + status.slice(1) : "Unknown";
  }
}

export const troubled = (status: RunStatus) => status === "failed" || status === "uncertain";

export interface ScheduleOutcome {
  status: RunStatus;
  at: Date;
  occurrence: string;
}

export interface Schedule {
  id: string;
  cron?: string;
  /** A one-time run, as the scheduler stores it. */
  at?: string;
  timezone?: string;
  provider?: string;
  sessionId?: string;
  isNew: boolean;
  sessionFile?: string;
  cwd: string;
  tmuxSession: string;
  prompt: string;
  enabled: boolean;
  /** A failed or uncertain run blocks further runs until the owner acknowledges it. */
  recoveryNeeded: boolean;
  lastOutcome?: ScheduleOutcome;
  /** A one-time schedule that already ran never runs again unless its time changes. */
  consumed: boolean;
}

export function parseSchedule(record: unknown): Schedule | undefined {
  const r = obj(record);
  const s = obj(r.schedule);
  const scheduleId = str(s.id);
  if (!scheduleId || (s.hub !== undefined && s.hub !== null)) return undefined;
  const outcome = obj(r.last_outcome);
  const status = str(outcome.status);
  return {
    id: scheduleId,
    cron: str(s.cron),
    at: str(s.at),
    timezone: str(s.timezone),
    provider: str(s.provider),
    sessionId: str(s.session_id),
    isNew: bool(s.new) ?? !str(s.session_id),
    sessionFile: str(s.session_file),
    cwd: str(s.cwd) ?? "",
    tmuxSession: str(s.tmux_session) ?? "",
    prompt: str(s.prompt) ?? "",
    enabled: bool(s.enabled) ?? false,
    recoveryNeeded: bool(r.recovery_needed) ?? false,
    lastOutcome: status ? { status, at: new Date(num(outcome.at_ms) ?? 0), occurrence: str(outcome.occurrence) ?? "" } : undefined,
    consumed: !!str(s.at) && str(r.last_claimed_at) === str(s.at),
  };
}

export function once(schedule: Schedule): Date | undefined {
  return parseInstant(schedule.at);
}

/** The next automatic run, if any. */
export function nextRun(schedule: Schedule, now = new Date()): Date | undefined {
  if (!schedule.enabled || schedule.recoveryNeeded) return undefined;
  if (schedule.cron) return parseCron(schedule.cron)?.next(now, schedule.timezone || "UTC");
  if (schedule.consumed) return undefined;
  // An overdue one-off runs once when the worker next evaluates it.
  return once(schedule);
}

/** The arguments for `create` and `update`, which replace every field. */
export function scheduleConfig(schedule: Schedule): Record<string, unknown> {
  const value: Record<string, unknown> = { id: schedule.id, cwd: schedule.cwd, tmux_session: schedule.tmuxSession, prompt: schedule.prompt };
  if (schedule.cron) {
    value.cron = schedule.cron;
    if (schedule.timezone) value.timezone = schedule.timezone;
  } else if (schedule.at) {
    value.at = schedule.at;
  }
  if (schedule.isNew) {
    value.new = true;
    if (schedule.provider) value.provider = schedule.provider;
  } else {
    value.provider = schedule.provider ?? null;
    value.session_id = schedule.sessionId ?? null;
    if (schedule.sessionFile) value.session_file = schedule.sessionFile;
  }
  return value;
}

export interface SchedulerStatus {
  running: boolean;
  schedules: Schedule[];
}

export function parseStatus(value: unknown): SchedulerStatus {
  const json = obj(value);
  return {
    running: bool(json.running) ?? false,
    schedules: arr(json.schedules)
      .map(parseSchedule)
      .filter((s): s is Schedule => !!s)
      .sort((a, b) => a.id.localeCompare(b.id, undefined, { sensitivity: "base" })),
  };
}

/** One past occurrence of a schedule. */
export interface ScheduleRun {
  key: string;
  schedule: string;
  occurrence: string;
  status: RunStatus;
  started: Date;
  /** Missing while in progress, or when interrupted. */
  finished?: Date;
  error?: string;
  tmuxSession?: string;
  manual: boolean;
  /** The app chat of the conversation this run started or resumed. */
  topic?: string;
}

export function parseRuns(value: unknown): ScheduleRun[] {
  const json = obj(value);
  const list = Array.isArray(value) ? value : arr(json.history);
  return list
    .flatMap((item) => {
      const r = obj(item);
      const schedule = str(r.id);
      const status = str(r.status);
      const started = num(r.started_ms);
      if (!schedule || !status || started === undefined) return [];
      const occurrence = str(r.occurrence) ?? "";
      const finished = num(r.finished_ms);
      return [
        {
          key: `${schedule}|${occurrence}|${started}`,
          schedule,
          occurrence,
          status,
          started: new Date(started),
          finished: finished !== undefined ? new Date(finished) : undefined,
          error: str(r.error),
          tmuxSession: str(obj(r.receipt).tmux_session),
          topic: str(r.topic),
          manual: !occurrence.startsWith("minute:") && !occurrence.startsWith("at:"),
        },
      ];
    })
    .reverse();
}

interface Field {
  values: Set<number>;
  wildcard: boolean;
}

function digits(text: string): number | undefined {
  return /^\d+$/.test(text) ? Number(text) : undefined;
}

function field(text: string, min: number, max: number, sunday = false): Field | undefined {
  if (!text) return undefined;
  const values = new Set<number>();
  for (const item of text.split(",")) {
    const parts = item.split("/");
    if (parts.length > 2) return undefined;
    const step = parts.length === 2 ? digits(parts[1]) : 1;
    if (!step || step <= 0 || step > max - min + 1) return undefined;
    let first: number;
    let last: number;
    const range = parts[0];
    if (range === "*") {
      [first, last] = [min, max];
    } else if (range.includes("-")) {
      const [a, b] = range.split("-").map(digits);
      if (a === undefined || b === undefined) return undefined;
      [first, last] = [a, b];
    } else {
      const a = digits(range);
      if (a === undefined) return undefined;
      [first, last] = [a, parts.length === 2 ? max : a];
    }
    if (first < min || last > max || first > last) return undefined;
    for (let value = first; value <= last; value += step) values.add(sunday && value === 7 ? 0 : value);
  }
  return { values, wildcard: text.startsWith("*") };
}

export interface Cron {
  next(after: Date, zone: string): Date | undefined;
}

/**
 * The scheduler's numeric five-field cron: `*`, lists, ranges, and steps. When both
 * day fields are restricted either may match; a field starting with `*` counts as
 * unrestricted, as in Vixie cron and the scheduler.
 */
export function parseCron(text: string): Cron | undefined {
  const fields = text.trim().split(/\s+/);
  if (fields.length !== 5) return undefined;
  const minute = field(fields[0], 0, 59);
  const hour = field(fields[1], 0, 23);
  const day = field(fields[2], 1, 31);
  const month = field(fields[3], 1, 12);
  const weekday = field(fields[4], 0, 7, true);
  if (!minute || !hour || !day || !month || !weekday) return undefined;
  const matchesDay = (d: number, w: number) => {
    const dom = day.values.has(d);
    const dow = weekday.values.has(w);
    return day.wildcard || weekday.wildcard ? dom && dow : dom || dow;
  };
  const hours = [...hour.values].sort((a, b) => a - b);
  const minutes = [...minute.values].sort((a, b) => a - b);
  return {
    next(after: Date, zone: string) {
      const z = validZone(zone) ? zone : "UTC";
      const p = zonedParts(after, z);
      // Leap-day schedules can wait years.
      for (let offset = 0; offset < 366 * 8; offset++) {
        const date = new Date(Date.UTC(p.year, p.month - 1, p.day + offset));
        const [y, m, d, w] = [date.getUTCFullYear(), date.getUTCMonth() + 1, date.getUTCDate(), date.getUTCDay()];
        if (!month.values.has(m) || !matchesDay(d, w)) continue;
        for (const h of hours) {
          for (const mi of minutes) {
            const candidate = zonedInstant(y, m, d, h, mi, z);
            if (candidate > after) return candidate;
          }
        }
      }
      return undefined;
    },
  };
}

const WEEKDAY_NAMES = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** Plain words for common patterns; undefined for anything else. */
export function describeCron(text: string): string | undefined {
  if (!parseCron(text)) return undefined;
  const f = text.trim().split(/\s+/);
  const minute = digits(f[0]);
  if (minute === undefined) {
    if (f.every((x) => x === "*")) return "Every minute";
    if (f[0].startsWith("*/") && f.slice(1).every((x) => x === "*")) return `Every ${f[0].slice(2)} minutes`;
    return undefined;
  }
  if (f.slice(1).every((x) => x === "*")) return `Every hour at :${String(minute).padStart(2, "0")}`;
  const hour = digits(f[1]);
  if (hour === undefined || f[3] !== "*") return undefined;
  const time = `${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}`;
  if (f[2] === "*") {
    if (f[4] === "*") return `Every day at ${time}`;
    if (f[4] === "1-5") return `Weekdays at ${time}`;
    if (["0,6", "6,0", "6-7"].includes(f[4])) return `Weekends at ${time}`;
    const list = f[4].split(",").map(digits);
    if (!list.length || list.some((d) => d === undefined || d > 7)) return undefined;
    return `Every ${list.map((d) => WEEKDAY_NAMES[(d as number) % 7]).join(", ")} at ${time}`;
  }
  if (f[4] === "*") {
    const day = digits(f[2]);
    return day === undefined ? undefined : `Monthly on day ${day} at ${time}`;
  }
  return undefined;
}

export const NEW_PROVIDERS = ["claude", "codex", "omp", "opencode"];
export const RESUME_PROVIDERS = ["claude", "codex", "omp", "opencode", "gemini", "aider"];

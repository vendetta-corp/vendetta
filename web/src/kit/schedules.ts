// Native Muxscope schedules, their runs, and the scheduler's five-field cron.
import { arr, bool, num, obj, str } from "./models";
import { parseInstant } from "./time";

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
  /** When it next runs by itself, as the scheduler sees it. */
  nextRun?: Date;
  /** Its cron in words, for common patterns. */
  description?: string;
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
    nextRun: parseInstant(r.next_run),
    description: str(r.description),
  };
}

export function once(schedule: Schedule): Date | undefined {
  return parseInstant(schedule.at);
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

/** A draft's timing as the scheduler reads it: its next run and cron in words. */
export interface TimingPreview {
  next?: Date;
  description?: string;
}

export function parsePreview(value: unknown): TimingPreview {
  const json = obj(value);
  return { next: parseInstant(json.next_run), description: str(json.description) };
}

export const NEW_PROVIDERS = ["claude", "codex", "omp", "opencode"];
export const RESUME_PROVIDERS = ["claude", "codex", "omp", "opencode", "gemini", "aider"];

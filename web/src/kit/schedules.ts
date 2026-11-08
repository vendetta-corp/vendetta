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

/** The conversation a reusing schedule's runs go to, once a run started one. */
export interface ScheduleConversation {
  provider: string;
  sessionId: string;
  /** What history entries carry: the one whose `topic` opens its chat. */
  conversationKey: string;
  sessionFile?: string;
  since: Date;
}

/** Whom each run prompts: a new agent, the same agent each time, or one exact conversation. */
export type ScheduleTarget = "new" | "reuse" | "resume";

export interface Schedule {
  id: string;
  cron?: string;
  /** A one-time run, as the scheduler stores it. */
  at?: string;
  /** No time of its own: it runs only with Run now or a webhook. */
  onDemand: boolean;
  timezone?: string;
  provider?: string;
  sessionId?: string;
  isNew: boolean;
  /** Each run prompts the agent the first one started. */
  reuse: boolean;
  /** A reusing schedule's agent, once a run started one. */
  conversation?: ScheduleConversation;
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
  /** From a project's muxscope.toml: read-only but for pause and run now. */
  file?: ScheduleFile;
}

/** Where a file schedule is declared: its folder, its id in the file, and the declared agent it prompts. */
export interface ScheduleFile {
  folder: string;
  id: string;
  agent?: string;
}

function parseSource(value: unknown): ScheduleFile | undefined {
  const source = obj(value);
  const folder = str(source.folder);
  const id = str(source.id);
  if (source.kind !== "file" || !folder || !id) return undefined;
  const agent = str(source.agent);
  return { folder, id, ...(agent ? { agent } : {}) };
}

export function parseSchedule(record: unknown): Schedule | undefined {
  const r = obj(record);
  const s = obj(r.schedule);
  const scheduleId = str(s.id);
  if (!scheduleId || (s.hub !== undefined && s.hub !== null)) return undefined;
  const outcome = obj(r.last_outcome);
  const status = str(outcome.status);
  const reuse = bool(s.reuse) === true;
  const remembered = obj(r.conversation);
  const sessionId = str(remembered.session_id);
  const key = str(remembered.conversation_key);
  const file = parseSource(s.source ?? r.source);
  return {
    id: scheduleId,
    cron: str(s.cron),
    at: str(s.at),
    onDemand: !str(s.cron) && !str(s.at),
    timezone: str(s.timezone),
    provider: str(s.provider),
    sessionId: str(s.session_id),
    isNew: !reuse && (bool(s.new) ?? !str(s.session_id)),
    reuse,
    conversation:
      sessionId && key
        ? { provider: str(remembered.provider) ?? str(s.provider) ?? "", sessionId, conversationKey: key, sessionFile: str(remembered.session_file), since: new Date(num(remembered.since_ms) ?? 0) }
        : undefined,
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
    ...(file ? { file } : {}),
  };
}

export function once(schedule: Schedule): Date | undefined {
  return parseInstant(schedule.at);
}

export function target(schedule: Schedule): ScheduleTarget {
  return schedule.reuse ? "reuse" : schedule.isNew ? "new" : "resume";
}

/** The arguments for `create` and `update`, which replace every field. */
export function scheduleConfig(schedule: Schedule): Record<string, unknown> {
  const value: Record<string, unknown> = { id: schedule.id, cwd: schedule.cwd, tmux_session: schedule.tmuxSession, prompt: schedule.prompt };
  if (schedule.cron) {
    value.cron = schedule.cron;
    if (schedule.timezone) value.timezone = schedule.timezone;
  } else if (schedule.at) {
    value.at = schedule.at;
  } else {
    value.on_demand = true;
  }
  if (schedule.reuse) {
    value.reuse = true;
    if (schedule.provider) value.provider = schedule.provider;
  } else if (schedule.isNew) {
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
  /** The webhook that ran it, by its ID. */
  webhook?: string;
  /** The agent a reusing schedule's run found gone, and started a new one in place of. */
  replaced?: { sessionId: string; reason: string };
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
      const receipt = obj(r.receipt);
      const replaced = obj(receipt.replaced);
      const replacedId = str(replaced.session_id);
      const webhook = /^webhook:([^:]+):/.exec(occurrence)?.[1];
      return [
        {
          key: `${schedule}|${occurrence}|${started}`,
          schedule,
          occurrence,
          status,
          started: new Date(started),
          finished: finished !== undefined ? new Date(finished) : undefined,
          error: str(r.error),
          tmuxSession: str(receipt.tmux_session),
          topic: str(r.topic),
          manual: !webhook && !occurrence.startsWith("minute:") && !occurrence.startsWith("at:"),
          ...(webhook ? { webhook } : {}),
          ...(replacedId ? { replaced: { sessionId: replacedId, reason: str(replaced.reason) ?? "" } } : {}),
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
/** The providers whose conversations a reusing schedule can prompt again and resume. */
export const REUSE_PROVIDERS = ["claude", "codex", "omp"];
export const RESUME_PROVIDERS = ["claude", "codex", "omp", "opencode", "gemini", "aider"];

// Native Muxscope schedules, their runs, and the scheduler's five-field cron.
import { obj, str } from "./models";
import * as kit from "./rust";
import { parseInstant } from "./time";

/** How an occurrence ended. A sent prompt is not the agent finishing the work. */
export type RunStatus = "succeeded" | "submitted" | "suppressed" | "failed" | "uncertain" | string;

export function runLabel(status: RunStatus): string {
  return kit.scheduleRunLabel(status);
}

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

/** One schedule as the kit read it (`schedules::Schedule`). */
interface KitSchedule {
  id: string;
  cron: string | null;
  at: string | null;
  onDemand: boolean;
  timezone: string | null;
  provider: string | null;
  sessionId: string | null;
  target: "new" | "reuse" | "session";
  sessionFile: string | null;
  cwd: string;
  tmuxSession: string;
  prompt: string;
  enabled: boolean;
  recoveryNeeded: boolean;
  lastStatus: string | null;
  lastAtMs: number | null;
  lastOccurrence: string | null;
  consumed: boolean;
  nextRunMs: number | null;
  description: string | null;
  conversation: { provider: string; sessionId: string; conversationKey: string; sessionFile: string | null; sinceMs: number } | null;
  file: { folder: string; id: string; agent: string | null } | null;
}

const some = <T>(value: T | null): T | undefined => (value === null ? undefined : value);

function fromKit(s: KitSchedule): Schedule {
  return {
    id: s.id,
    cron: some(s.cron),
    at: some(s.at),
    onDemand: s.onDemand,
    timezone: some(s.timezone),
    provider: some(s.provider),
    sessionId: some(s.sessionId),
    isNew: s.target === "new",
    reuse: s.target === "reuse",
    conversation: s.conversation ? { provider: s.conversation.provider, sessionId: s.conversation.sessionId, conversationKey: s.conversation.conversationKey, sessionFile: some(s.conversation.sessionFile), since: new Date(s.conversation.sinceMs) } : undefined,
    sessionFile: some(s.sessionFile),
    cwd: s.cwd,
    tmuxSession: s.tmuxSession,
    prompt: s.prompt,
    enabled: s.enabled,
    recoveryNeeded: s.recoveryNeeded,
    lastOutcome: s.lastStatus !== null ? { status: s.lastStatus, at: new Date(s.lastAtMs ?? 0), occurrence: s.lastOccurrence ?? "" } : undefined,
    consumed: s.consumed,
    nextRun: s.nextRunMs !== null ? new Date(s.nextRunMs) : undefined,
    description: some(s.description),
    ...(s.file ? { file: { folder: s.file.folder, id: s.file.id, ...(s.file.agent ? { agent: s.file.agent } : {}) } } : {}),
  };
}

export function parseSchedule(record: unknown): Schedule | undefined {
  return parseStatus({ schedules: [record] }).schedules[0];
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
  const read = JSON.parse(kit.schedulesRead(JSON.stringify(value ?? null))) as { running: boolean; schedules: KitSchedule[] };
  return { running: read.running, schedules: read.schedules.map(fromKit) };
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
  /** What triggered it: its source and name, such as `webhook deploy`. */
  trigger?: string;
  /** The agent a reusing schedule's run found gone, and started a new one in place of. */
  replaced?: { sessionId: string; reason: string };
  /** The app chat of the conversation this run started or resumed. */
  topic?: string;
}

export function parseRuns(value: unknown): ScheduleRun[] {
  type KitRun = { schedule: string; occurrence: string; status: string; startedMs: number; finishedMs: number | null; error: string | null; tmuxSession: string | null; manual: boolean; trigger: string | null; topic: string | null; replaced: string | null; replacedCause: string | null };
  const runs = JSON.parse(kit.scheduleRunsRead(JSON.stringify(value ?? null))) as KitRun[];
  return runs.map((r) => ({
    key: `${r.schedule}|${r.occurrence}|${r.startedMs}`,
    schedule: r.schedule,
    occurrence: r.occurrence,
    status: r.status,
    started: new Date(r.startedMs),
    finished: r.finishedMs !== null ? new Date(r.finishedMs) : undefined,
    error: some(r.error),
    tmuxSession: some(r.tmuxSession),
    topic: some(r.topic),
    manual: r.manual,
    ...(r.trigger ? { trigger: r.trigger } : {}),
    ...(r.replaced ? { replaced: { sessionId: r.replaced, reason: r.replacedCause ?? "missing" } } : {}),
  }));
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

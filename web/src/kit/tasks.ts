// The Master's personal tasks from the hub, their edits, and the calendar agenda.
import { arr, bool, num, obj, str } from "./models";
import { addDays, dayString, localZone, parseInstant, stamp, startOfDay, validZone, zonedInstant } from "./time";

/** A hub date: a whole day, or an exact moment, in a named time zone. */
export type HubTime = { kind: "day"; date: string; zone: string } | { kind: "moment"; at: Date; zone: string };

export function parseHubTime(value: unknown, fallback: string): HubTime | undefined {
  const json = obj(value);
  const zone = str(json.zone) ?? fallback;
  const date = str(json.date);
  if (date) return { kind: "day", date, zone };
  const at = parseInstant(json.instant);
  return at ? { kind: "moment", at, zone } : undefined;
}

export function hubTimeJson(time: HubTime): Record<string, string> {
  return time.kind === "day" ? { date: time.date, zone: time.zone } : { instant: stamp(time.at), zone: time.zone };
}

function dayStart(date: string, zone: string): Date | undefined {
  const [y, m, d] = date.split("-").map(Number);
  if (!y || !m || !d) return undefined;
  return zonedInstant(y, m, d, 0, 0, validZone(zone) ? zone : localZone());
}

/** The start of the day, or the moment. */
export function hubStart(time: HubTime): Date | undefined {
  return time.kind === "moment" ? time.at : dayStart(time.date, time.zone);
}

/** When a deadline passes: the end of a whole day, or the moment. */
export function hubEnd(time: HubTime): Date | undefined {
  if (time.kind === "moment") return time.at;
  const start = dayStart(time.date, time.zone);
  return start ? addDays(start, 1, validZone(time.zone) ? time.zone : localZone()) : undefined;
}

export function sameHubTime(a?: HubTime, b?: HubTime): boolean {
  if (!a || !b) return a === b;
  if (a.kind !== b.kind || a.zone !== b.zone) return false;
  return a.kind === "day" ? a.date === (b as typeof a).date : Math.floor(a.at.getTime() / 1000) === Math.floor((b as typeof a).at.getTime() / 1000);
}

export type TaskStatus = "open" | "in_progress" | "blocked" | "done" | "canceled";
export type TaskPriority = "low" | "normal" | "high" | "urgent";

export const statusLabel: Record<TaskStatus, string> = {
  open: "Open",
  in_progress: "In progress",
  blocked: "Blocked",
  done: "Done",
  canceled: "Canceled",
};
export const PRIORITIES: TaskPriority[] = ["low", "normal", "high", "urgent"];
export const priorityRank = (p: TaskPriority) => PRIORITIES.indexOf(p);

export interface PersonalTask {
  id: string;
  /** The version this view is based on; an edit naming an older one conflicts. */
  hash: string;
  title: string;
  /** Multiline notes under the title, such as a list. */
  details: string;
  status: TaskStatus;
  priority: TaskPriority;
  scheduled?: HubTime;
  deadline?: HubTime;
  snoozedUntil?: Date;
  nextReminder?: Date;
  /** The Muxscope projects this task belongs to; none makes it personal. The first is where it groups. */
  projectIds: string[];
}

function parseTask(value: unknown, zone: string): PersonalTask | undefined {
  const json = obj(value);
  const id = str(json.id);
  const hash = str(json.hash);
  const title = str(json.title);
  if (!id || !hash || title === undefined) return undefined;
  const status = str(json.status) as TaskStatus;
  const priority = str(json.priority) as TaskPriority;
  return {
    id,
    hash,
    title,
    details: str(json.details) ?? "",
    status: statusLabel[status] ? status : "open",
    priority: PRIORITIES.includes(priority) ? priority : "normal",
    scheduled: parseHubTime(json.scheduled, zone),
    deadline: parseHubTime(json.deadline, zone),
    snoozedUntil: parseInstant(json.snoozed_until),
    nextReminder: parseInstant(json.next_reminder),
    projectIds: arr(json.project_ids).filter((p): p is string => typeof p === "string"),
  };
}

export function overdue(task: PersonalTask, now = new Date()): boolean {
  const end = task.deadline && hubEnd(task.deadline);
  return !!end && end <= now;
}

export function snoozed(task: PersonalTask, now = new Date()): boolean {
  return !!task.snoozedUntil && task.snoozedUntil > now;
}

/** When the task next matters: its deadline, or else its start. */
function due(task: PersonalTask): Date | undefined {
  return (task.deadline && hubEnd(task.deadline)) ?? (task.scheduled && hubStart(task.scheduled));
}

export interface TaskList {
  available: boolean;
  message?: string;
  tasks: PersonalTask[];
  /** The hub's home time zone, for new dates. */
  timezone: string;
  /** Captures still waiting for the Master to interpret. */
  pending: number;
}

export function parseTaskList(frame: Record<string, unknown>): TaskList {
  if (bool(frame.available) !== true || !Array.isArray(frame.tasks)) {
    return { available: false, message: str(frame.message) ?? "Tasks are unavailable", tasks: [], timezone: "UTC", pending: 0 };
  }
  const zone = str(frame.timezone) ?? localZone();
  return {
    available: true,
    tasks: arr(frame.tasks).map((t) => parseTask(t, zone)).filter((t): t is PersonalTask => !!t),
    timezone: zone,
    pending: num(frame.pending) ?? 0,
  };
}

/** Overdue first, then by deadline or start, then priority; undated last. */
export function ordered(list: TaskList, now = new Date()): PersonalTask[] {
  return list.tasks.slice().sort((a, b) => {
    const la = overdue(a, now);
    const lb = overdue(b, now);
    if (la !== lb) return la ? -1 : 1;
    const da = due(a);
    const db = due(b);
    if (da && db && da.getTime() !== db.getTime()) return da.getTime() - db.getTime();
    if (da && !db) return -1;
    if (!da && db) return 1;
    if (a.priority !== b.priority) return priorityRank(b.priority) - priorityRank(a.priority);
    return a.title.localeCompare(b.title, undefined, { sensitivity: "base" });
  });
}

/** Tasks by project: personal ones first, then projects by name, each ordered. */
export function grouped(list: TaskList, now = new Date()): { project?: string; tasks: PersonalTask[] }[] {
  const all = ordered(list, now);
  const projects = [...new Set(all.flatMap((t) => (t.projectIds[0] ? [t.projectIds[0]] : [])))].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: "base" }));
  return [undefined, ...projects].flatMap((project) => {
    const tasks = all.filter((t) => t.projectIds[0] === project);
    return tasks.length ? [{ project, tasks }] : [];
  });
}

/** Open tasks filed under a project. */
export function countIn(list: TaskList | undefined, project: string): number {
  return list?.tasks.filter((t) => t.projectIds.includes(project) && t.status !== "done" && t.status !== "canceled").length ?? 0;
}

/**
 * One owner edit to a personal task, sent once under its own mutation ID. Edits
 * carry the hash they were based on, so a change made elsewhere conflicts instead
 * of being overwritten.
 */
export interface TaskChange {
  id?: string;
  hash?: string;
  patch: Record<string, unknown>;
  mutationId: string;
}

export function taskChange(task: PersonalTask | undefined, patch: Record<string, unknown>): TaskChange {
  return { id: task?.id, hash: task?.hash, patch, mutationId: "app-" + crypto.randomUUID() };
}

export const changeStatus = (task: PersonalTask, status: TaskStatus) => taskChange(task, { status });
export const changePriority = (task: PersonalTask, priority: TaskPriority) => taskChange(task, { priority });

/** Snoozing changes only the snooze; deadlines and starts stay where they are. */
export const changeSnooze = (task: PersonalTask, until?: Date) => taskChange(task, { snoozed_until: until ? stamp(until) : null });

/** The hub keeps at most this many bytes of notes. */
export const MAX_NOTES = 16 * 1024;

/** A new task, or a task's title, notes, and dates. Dates are explicit, so words in the title are never read as dates. */
export function changeDetails(
  task: PersonalTask | undefined,
  fields: { title: string; notes?: string; scheduled?: HubTime; deadline?: HubTime; priority?: TaskPriority; status?: TaskStatus; projects?: string[] },
): TaskChange {
  const patch: Record<string, unknown> = {
    title: fields.title.trim(),
    scheduled: fields.scheduled ? hubTimeJson(fields.scheduled) : null,
    deadline: fields.deadline ? hubTimeJson(fields.deadline) : null,
  };
  if (fields.priority && fields.priority !== task?.priority) patch.priority = fields.priority;
  if (fields.status && fields.status !== task?.status) patch.status = fields.status;
  const notes = fields.notes?.trim();
  if (notes !== undefined && notes !== (task?.details ?? "")) patch.details = notes;
  if (fields.projects && fields.projects.join("\n") !== (task?.projectIds ?? []).join("\n")) patch.project_ids = fields.projects;
  return taskChange(task, patch);
}

export function changeArgs(change: TaskChange): Record<string, unknown> {
  const value: Record<string, unknown> = { mutation_id: change.mutationId, patch: change.patch };
  if (change.id) value.id = change.id;
  if (change.hash) value.expected_hash = change.hash;
  return value;
}

/** A task on a calendar day: when it starts or is due, at an hour or for the whole day. */
export interface AgendaEntry {
  id: string;
  task: PersonalTask;
  kind: "start" | "deadline";
  /** Undefined for a whole-day date. */
  time?: Date;
  /** A passed start of an unfinished task shows on today, carrying its planned date. */
  carriedFrom?: HubTime;
}

/** The tasks on the day containing `day` in the hub's zone: whole-day dates first, then timed. */
export function agenda(list: TaskList, day: Date, now = new Date()): AgendaEntry[] {
  const zone = validZone(list.timezone) ? list.timezone : localZone();
  const entries: AgendaEntry[] = [];
  const isToday = dayString(day, zone) === dayString(now, zone);
  const todayStart = startOfDay(now, zone);
  const target = dayString(day, zone);
  for (const task of list.tasks) {
    const scheduledStart = task.scheduled && hubStart(task.scheduled);
    // Active tasks whose start day has passed move up to today.
    if (isToday && task.scheduled && scheduledStart && startOfDay(scheduledStart, zone) < todayStart) {
      entries.push({ id: `${task.id}-start`, task, kind: "start", carriedFrom: task.scheduled });
    }
    for (const [kind, time] of [
      ["start", task.scheduled],
      ["deadline", task.deadline],
    ] as const) {
      const start = time && hubStart(time);
      if (!time || !start) continue;
      // A passed start has moved to today and leaves its old day.
      if (kind === "start" && startOfDay(start, zone) < todayStart) continue;
      if (time.kind === "day") {
        // A whole day is a date in its own zone; compare dates, not instants.
        if (time.date === target) entries.push({ id: `${task.id}-${kind}`, task, kind });
      } else if (dayString(start, zone) === target) {
        entries.push({ id: `${task.id}-${kind}`, task, kind, time: start });
      }
    }
  }
  return entries.sort((a, b) => {
    if (!a.time && b.time) return -1;
    if (a.time && !b.time) return 1;
    if (a.time && b.time && a.time.getTime() !== b.time.getTime()) return a.time.getTime() - b.time.getTime();
    return a.task.title.localeCompare(b.task.title);
  });
}

/** How many entries fall on each of `count` days from the day of `start`. */
export function load(list: TaskList, start: Date, count: number, now = new Date()): number[] {
  const zone = validZone(list.timezone) ? list.timezone : localZone();
  const first = startOfDay(start, zone);
  return Array.from({ length: count }, (_, offset) => agenda(list, addDays(first, offset, zone), now).length);
}

/** Snooze times in the hub's time zone. */
export const SNOOZES = [
  { id: "hour", title: "1 hour" },
  { id: "evening", title: "This evening" },
  { id: "tomorrow", title: "Tomorrow morning" },
  { id: "week", title: "Next week" },
] as const;

export function snoozeDate(choice: (typeof SNOOZES)[number]["id"], zone: string, now = new Date()): Date {
  const z = validZone(zone) ? zone : localZone();
  const today = startOfDay(now, z);
  const at = (day: Date, hour: number) => {
    const [y, m, d] = dayString(day, z).split("-").map(Number);
    return zonedInstant(y, m, d, hour, 0, z);
  };
  switch (choice) {
    case "hour":
      return new Date(now.getTime() + 3600_000);
    case "evening": {
      const evening = at(today, 18);
      return evening.getTime() > now.getTime() + 900_000 ? evening : at(addDays(today, 1, z), 18);
    }
    case "tomorrow":
      return at(addDays(today, 1, z), 9);
    case "week": {
      let day = addDays(today, 1, z);
      for (let i = 0; i < 7 && new Intl.DateTimeFormat("en-US", { weekday: "short", timeZone: z }).format(day) !== "Mon"; i++) {
        day = addDays(day, 1, z);
      }
      return at(day, 9);
    }
  }
}

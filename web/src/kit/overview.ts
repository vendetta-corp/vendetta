// The overview the server prepares: agents by what they need, recent ends,
// the next scheduled runs, and today's tasks. The client only formats times.
import { obj, parseMachine } from "./models";
import { parseShared } from "./sharing";
import type * as Wire from "./wire";

export type Overview = Wire.Overview;
export type OverviewAgent = Wire.OverviewAgent;
export type OverviewMessage = Wire.OverviewMessage;
export type OverviewProject = Wire.OverviewProject;

export function parseOverview(value: unknown): Overview | undefined {
  const overview = obj(value);
  const lists = ["attention", "running", "ready", "ended", "projects"].every((key) => Array.isArray(overview[key]));
  if (!lists || !overview.schedules || !overview.tasks) return undefined;
  const parsed = overview as unknown as Overview;
  const agents = (list: OverviewAgent[]) =>
    list.map((agent) => {
      const { machine: raw, shared: rawShared, ...rest } = agent;
      const machine = parseMachine(raw);
      const shared = parseShared(rawShared);
      // A share is its sharer and link alone; the wire's other fields are not read.
      return { ...rest, ...(machine ? { machine } : {}), ...(shared ? { shared: shared as Wire.SharedFrom } : {}) };
    });
  return { ...parsed, attention: agents(parsed.attention), running: agents(parsed.running), ready: agents(parsed.ready), ended: agents(parsed.ended) };
}

/** The overview's one-line verdict. */
export function headline(overview: Overview): string {
  if (overview.attention.length) return overview.attention.length === 1 ? "one agent needs you" : `${overview.attention.length} agents need you`;
  if (overview.running.length) return "agents at work";
  return "all quiet";
}

/** How long ago, briefly; nothing when the time is unknown. */
export function ago(ms: number, now = Date.now()): string {
  if (ms <= 0) return "";
  const seconds = Math.max(0, Math.floor((now - ms) / 1000));
  if (seconds < 60) return "now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86_400) return `${Math.floor(seconds / 3600)}h`;
  return `${Math.floor(seconds / 86_400)}d`;
}

function dayKey(date: Date, zone?: string): string {
  return date.toLocaleDateString("en-CA", { timeZone: zone });
}

/** A coming time: the hour today, else its day too, and how soon. */
export function when(ms: number, now = Date.now(), zone?: string): string {
  const at = new Date(ms);
  const time = at.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", timeZone: zone });
  const days = Math.round((Date.parse(dayKey(at, zone)) - Date.parse(dayKey(new Date(now), zone))) / 86_400_000);
  // A weekday names a day only within the coming week.
  const sameYear = at.toLocaleDateString("en-GB", { year: "numeric", timeZone: zone }) === new Date(now).toLocaleDateString("en-GB", { year: "numeric", timeZone: zone });
  const day =
    days === 0
      ? ""
      : days === 1
        ? "tomorrow "
        : days > 1 && days < 7
          ? at.toLocaleDateString("en-GB", { weekday: "short", timeZone: zone }) + " "
          : at.toLocaleDateString("en-GB", sameYear ? { weekday: "short", day: "numeric", month: "short", timeZone: zone } : { day: "numeric", month: "short", year: "numeric", timeZone: zone }) + " ";
  const minutes = Math.max(0, Math.floor((ms - now) / 60_000));
  const soon = minutes === 0 ? " · now" : minutes < 60 ? ` · in ${minutes}m` : minutes < 1440 ? ` · in ${Math.floor(minutes / 60)}h` : "";
  return `${day}${time}${soon}`;
}

/** When a task of today is due: overdue, since its passed start, a time, or the whole day. */
export function taskDue(task: Wire.OverviewTask, zone?: string, now = Date.now()): string {
  if (task.overdue) return "overdue";
  if (!task.deadline && task.due_ms !== undefined && dayKey(new Date(task.due_ms), zone) < dayKey(new Date(now), zone)) {
    return `since ${new Date(task.due_ms).toLocaleDateString("en-GB", { day: "numeric", month: "short", timeZone: zone })}`;
  }
  if (task.all_day || task.due_ms === undefined) return "today";
  return new Date(task.due_ms).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", timeZone: zone });
}

export const problemLabel: Record<Wire.ScheduleProblem, string> = {
  failed: "Last run failed",
  uncertain: "Last run uncertain",
  recovery: "Needs recovery",
};

// The overview's agents and times as plugin pages show them: an agent card's
// agent, and when a run or a task comes up.
import type * as Wire from "./wire";

export type OverviewAgent = Wire.OverviewAgent;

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

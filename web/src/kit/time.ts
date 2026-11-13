// Calendar arithmetic in a named IANA time zone, using only Intl.

export interface ZonedParts {
  year: number;
  month: number;
  day: number;
  hour: number;
  minute: number;
  second: number;
  /** 0 is Sunday. */
  weekday: number;
}

const formatters = new Map<string, Intl.DateTimeFormat>();
const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

export function localZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
}

export function validZone(zone: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: zone });
    return true;
  } catch {
    return false;
  }
}

function formatter(zone: string): Intl.DateTimeFormat {
  const safe = validZone(zone) ? zone : localZone();
  let f = formatters.get(safe);
  if (!f) {
    f = new Intl.DateTimeFormat("en-US", {
      timeZone: safe,
      hourCycle: "h23",
      year: "numeric",
      month: "numeric",
      day: "numeric",
      hour: "numeric",
      minute: "numeric",
      second: "numeric",
      weekday: "short",
    });
    formatters.set(safe, f);
  }
  return f;
}

export function zonedParts(date: Date, zone: string): ZonedParts {
  const parts: Record<string, string> = {};
  for (const part of formatter(zone).formatToParts(date)) parts[part.type] = part.value;
  return {
    year: Number(parts.year),
    month: Number(parts.month),
    day: Number(parts.day),
    hour: Number(parts.hour) % 24,
    minute: Number(parts.minute),
    second: Number(parts.second),
    weekday: WEEKDAYS.indexOf(parts.weekday),
  };
}

/** The instant of a wall time in `zone`; a time skipped by a daylight jump lands just after the gap. */
export function zonedInstant(year: number, month: number, day: number, hour: number, minute: number, zone: string): Date {
  const wall = Date.UTC(year, month - 1, day, hour, minute);
  let guess = wall;
  for (let i = 0; i < 3; i++) {
    const p = zonedParts(new Date(guess), zone);
    const seen = Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute);
    const delta = wall - seen;
    if (delta === 0) break;
    guess += delta;
  }
  return new Date(guess);
}

export function dayString(date: Date, zone: string): string {
  const p = zonedParts(date, zone);
  return `${p.year.toString().padStart(4, "0")}-${String(p.month).padStart(2, "0")}-${String(p.day).padStart(2, "0")}`;
}

export function startOfDay(date: Date, zone: string): Date {
  const p = zonedParts(date, zone);
  return zonedInstant(p.year, p.month, p.day, 0, 0, zone);
}

export function addDays(date: Date, days: number, zone: string): Date {
  const p = zonedParts(date, zone);
  const shifted = new Date(Date.UTC(p.year, p.month - 1, p.day + days));
  return zonedInstant(shifted.getUTCFullYear(), shifted.getUTCMonth() + 1, shifted.getUTCDate(), p.hour, p.minute, zone);
}

export function sameDay(a: Date, b: Date, zone: string): boolean {
  return dayString(a, zone) === dayString(b, zone);
}

/** Monday-first week start, matching the hub's calendar. */
export function startOfWeek(date: Date, zone: string): Date {
  const p = zonedParts(date, zone);
  const back = (p.weekday + 6) % 7;
  return startOfDay(addDays(date, -back, zone), zone);
}

/** RFC 3339 with any number of fractional digits, which the hub writes. */
export function parseInstant(text: unknown): Date | undefined {
  if (typeof text !== "string" || !text) return undefined;
  const date = new Date(text);
  return Number.isNaN(date.getTime()) ? undefined : date;
}

/** Whole-second UTC, as the hub and scheduler expect. */
export function stamp(date: Date): string {
  return new Date(Math.floor(date.getTime() / 1000) * 1000).toISOString().replace(".000Z", "Z");
}

/** formatTime's formatters by zone: making one costs far more than formatting with it. */
const timeFormats = new Map<string, Intl.DateTimeFormat>();

export function formatTime(date: Date, zone?: string): string {
  let f = timeFormats.get(zone ?? "");
  if (!f) {
    f = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: zone && validZone(zone) ? zone : undefined });
    timeFormats.set(zone ?? "", f);
  }
  return f.format(date);
}

/** Compact days: "Today", "Tomorrow", "Fri 30 Oct", with the year when it differs. */
export function formatDay(date: Date, zone?: string, now = new Date()): string {
  const z = zone && validZone(zone) ? zone : localZone();
  const today = dayString(now, z);
  const that = dayString(date, z);
  if (that === today) return "Today";
  if (that === dayString(addDays(now, 1, z), z)) return "Tomorrow";
  if (that === dayString(addDays(now, -1, z), z)) return "Yesterday";
  const sameYear = zonedParts(date, z).year === zonedParts(now, z).year;
  return new Intl.DateTimeFormat(undefined, { weekday: "short", day: "numeric", month: "short", year: sameYear ? undefined : "numeric", timeZone: z }).format(date);
}

export function formatMoment(date: Date, zone?: string, now = new Date()): string {
  return `${formatDay(date, zone, now)} ${formatTime(date, zone)}`;
}

/** "3m", "2h", "5d": how long ago, for list rows. */
export function relative(ts: number, now = Date.now()): string {
  const seconds = Math.max(0, Math.round((now - ts) / 1000));
  if (seconds < 45) return "now";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.round(hours / 24);
  if (days < 7) return `${days}d`;
  shortDate ??= new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short" });
  return shortDate.format(new Date(ts));
}
let shortDate: Intl.DateTimeFormat | undefined;

export function clock(seconds: number): string {
  const total = Math.max(0, Math.round(seconds));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

// The jump dialog's order, from the shared Rust kit (crates/kit/src/switcher.rs),
// and the visits this device remembers for it.
import * as kit from "./rust";

/** One entry of the jump dialog: a chat, or a project. */
export interface SwitcherEntry {
  title: string;
  /** A chat's project; none for a project, the Master, or a chat in none. */
  project?: string;
  /** Where a chat runs (`AgentPlace.full`); none when unnamed. */
  place?: string;
  /** When it was last active, in milliseconds; a project's newest chat's. */
  activity: number;
  exited?: boolean;
  /** Muted by the owner or its manager: it ranks after the unmuted. */
  muted?: boolean;
  isProject?: boolean;
  /** When this device last showed it, in milliseconds; none if never. */
  visited?: number;
  /** It is the one shown now. */
  current?: boolean;
}

/** The entries' indexes as the dialog lists them for `query`, at most `limit`. */
export function rankSwitcher(entries: readonly SwitcherEntry[], query: string, limit: number): number[] {
  const flags = Uint8Array.from(entries, (e) => (e.exited ? 1 : 0) | (e.isProject ? 2 : 0) | (e.current ? 4 : 0) | (e.muted ? 8 : 0));
  return [
    ...kit.switcherRank(
      entries.map((e) => e.title),
      entries.map((e) => e.project ?? ""),
      entries.map((e) => e.place ?? ""),
      Float64Array.from(entries, (e) => e.activity),
      Float64Array.from(entries, (e) => e.visited ?? -1),
      flags,
      query,
      limit,
    ),
  ];
}

/** How many visits a device keeps: the newest. */
export const VISITS_KEPT = 300;

/** A chat's key among the visits. */
export const chatVisit = (topic: string) => `chat:${topic}`;
/** A project's key among the visits, by its name as the chat list shows it. */
export const projectVisit = (project: string) => `project:${project}`;

/** The visits with `key` shown at `at`, only the newest `kept` remembered. */
export function withVisit(visits: Readonly<Record<string, number>>, key: string, at: number, kept = VISITS_KEPT): Record<string, number> {
  const next = { ...visits, [key]: at };
  const keys = Object.keys(next);
  if (keys.length <= kept) return next;
  const newest = keys.sort((a, b) => next[b] - next[a]).slice(0, kept);
  return Object.fromEntries(newest.map((k) => [k, next[k]]));
}

/** Visits as storage gave them: anything that is not a key's time is dropped. */
export function readVisits(raw: unknown): Record<string, number> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  return Object.fromEntries(Object.entries(raw as Record<string, unknown>).filter((e): e is [string, number] => typeof e[1] === "number" && Number.isFinite(e[1])));
}

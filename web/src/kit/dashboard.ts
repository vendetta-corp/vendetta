// The dashboard's lanes, from the shared kit, and what each card says, as iOS words it.
import { type Overview, type OverviewAgent } from "./overview";
import * as kit from "./rust";

export type LaneId = "needs" | "working" | "ready" | "ended";
export type ListName = "attention" | "running" | "ready" | "ended";

/** One agent on the dashboard: which overview list holds it, where, under a key that follows it between lanes. */
export interface DashboardCard {
  key: string;
  list: ListName;
  index: number;
}

export interface Lane {
  id: LaneId;
  cards: DashboardCard[];
}

/** The lanes, and the projects, providers, and managers' chats the filters offer. */
export interface Dashboard {
  lanes: Lane[];
  projects: string[];
  providers: string[];
  /** The chats of the managers on the dashboard, by title. */
  managers: string[];
}

/** What the owner narrowed the dashboard to; empty lists keep everything. `managers` are chats: each with its whole team. */
export interface Filter {
  projects: string[];
  providers: string[];
  managers: string[];
  query: string;
}

export const NO_FILTER: Filter = { projects: [], providers: [], managers: [], query: "" };

/** Whether a filter narrows anything. */
export const filtering = (f: Filter) => f.projects.length + f.providers.length + f.managers.length > 0 || !!f.query.trim();

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

/** A filter as this device kept it; anything it cannot read is no filter. */
export function keptFilter(value: unknown): Filter {
  const v = (value && typeof value === "object" ? value : {}) as Record<string, unknown>;
  return { projects: strings(v.projects), providers: strings(v.providers), managers: strings(v.managers), query: typeof v.query === "string" ? v.query : "" };
}

export const LANES: readonly LaneId[] = ["needs", "working", "ready", "ended"];

export const laneTitle: Record<LaneId, string> = { needs: "Needs you", working: "Working", ready: "Ready", ended: "Ended today" };

/**
 * The lanes for the overview as the server sent it, narrowed by the filter;
 * `teams` is every chat's managers, as the chats say, which the team filter follows.
 */
export function dashboardLanes(overviewJson: string, filter: Filter, teams: Record<string, string[]> = {}): Dashboard {
  return JSON.parse(kit.dashboardLanes(overviewJson, JSON.stringify({ ...filter, teams }))) as Dashboard;
}

/** The agent a card shows. */
export function cardAgent(overview: Overview, card: DashboardCard): OverviewAgent | undefined {
  return overview[card.list][card.index];
}

/** The top bar's verdict: how many need the owner and how many work, or all quiet. */
export function verdict(overview: Pick<Overview, "attention" | "running">): string {
  const needs = overview.attention.length;
  const working = overview.running.length;
  const parts = [needs ? `${needs} ${needs === 1 ? "agent needs" : "agents need"} you` : "", working ? `${working} working` : ""].filter(Boolean);
  return parts.length ? parts.join(" · ") : "all quiet";
}

/** What a ready card says: the agent's newest reply, else what the server says it does. */
export function lastReply(agent: Pick<OverviewAgent, "peek" | "detail">): string {
  const reply = agent.peek?.filter((m) => !m.owner && m.text.trim()).at(-1);
  return reply?.text ?? agent.detail;
}

/** The lane a phone opens on: Needs you when anything needs the owner, else Working. */
export function openingLane(dashboard: Pick<Dashboard, "lanes">): LaneId {
  return dashboard.lanes.find((lane) => lane.id === "needs")?.cards.length ? "needs" : "working";
}

/** A todo list's share done, 0 to 1. */
export function todoShare(todo: { done: number; total: number }): number {
  return todo.total > 0 ? Math.min(1, Math.max(0, todo.done / todo.total)) : 0;
}

/** A team badge's words: a manager's team size, or a member's first manager. */
export function teamBadge(manager: boolean, members: number, firstManager?: string): string | undefined {
  if (manager) return `Manages ${members}`;
  return firstManager ? `↳ ${firstManager}` : undefined;
}

// Managers and their teams: what the owner can select, and who can take a selection in.
import { type ChatState, tree } from "./chatState";
import { type AgentState, type Topic } from "./models";
import { type ChatAction, allows } from "./sharing";
import { teamMemberNames, teamMemberSpoken, teamOrder as teamPlaces, teamShortened } from "./rust";

/** How many chats a manager's team has, wherever they are listed. */
export function teamSize(state: Pick<ChatState, "topics">, manager: string): number {
  let size = 0;
  for (const topic of Object.values(state.topics)) if (topic.id !== manager && topic.managers?.includes(manager)) size++;
  return size;
}

/** Agents can be selected; the Master, the root over every team, never. */
export function selectable(topic: Topic | undefined): topic is Topic {
  return !!topic && !topic.master;
}

/** Whether every chosen chat takes an action: one that another person shares may leave it to them. */
export function allAllow(state: Pick<ChatState, "topics">, chosen: Iterable<string>, action: ChatAction): boolean {
  return [...chosen].every((id) => allows(state.topics[id]?.shared, action));
}

/** Agents that can manage others: never the Master, nor one of another person's. */
export function canManage(topic: Topic): boolean {
  return selectable(topic) && allows(topic.shared, "team");
}

/** A team as its manager's window lists it: who waits on the owner first, then who works, by name. */
export function teamOrder(team: readonly Topic[]): Topic[] {
  return Array.from(teamPlaces(team.map((t) => t.state), team.map((t) => t.title)), (at) => team[at]);
}

/** A chat's managers known here, without itself: its own, oldest first. */
export function managersOf(state: Pick<ChatState, "topics">, id: string): string[] {
  return (state.topics[id]?.managers ?? []).filter((m) => m !== id && !!state.topics[m]);
}

/** A chat's managers at any depth, nearest first, as far as chats here know them; each once, never past a loop. */
export function above(state: Pick<ChatState, "topics">, id: string): string[] {
  const found: string[] = [];
  let level = [id];
  while (level.length) {
    const next: string[] = [];
    for (const at of level) for (const m of state.topics[at]?.managers ?? []) if (m !== id && !found.includes(m)) found.push(m), next.push(m);
    level = next;
  }
  return found;
}

/** Every manager's team by state, worked out once for a set of chats: rows ask on each change of the store. */
const teamsByState = new WeakMap<ChatState["topics"], Map<string, AgentState[]>>();

/** The states of everyone in a manager's team, at any depth, but for those that have ended. */
export function teamStates(state: Pick<ChatState, "topics">, manager: string): readonly AgentState[] {
  let teams = teamsByState.get(state.topics);
  if (!teams) {
    teams = new Map();
    for (const topic of Object.values(state.topics)) {
      if (topic.state === "exited" || !topic.managers?.length) continue;
      for (const id of above(state, topic.id)) {
        const team = teams.get(id);
        if (team) team.push(topic.state);
        else teams.set(id, [topic.state]);
      }
    }
    teamsByState.set(state.topics, teams);
  }
  return teams.get(manager) ?? [];
}

/**
 * Agents that can take the chosen chats into their team, in list order, managers
 * first: neither the Master, another person's, one of the chosen, one already managing
 * every one of them, nor one in a chosen chat's team at any depth, which would make a loop.
 */
export function managerChoices(state: ChatState, chosen: Iterable<string>): Topic[] {
  const taken = new Set(chosen);
  const seen = new Set<string>();
  // A member of several managers is listed beneath each: once here.
  const listed = tree(state).sections.flatMap((section) => section.topics).filter((t) => !seen.has(t.id) && !!seen.add(t.id));
  const managesAll = (id: string) => [...taken].every((member) => state.topics[member]?.managers?.includes(id));
  const choices = listed.filter((topic) => canManage(topic) && !taken.has(topic.id) && !managesAll(topic.id) && !above(state, topic.id).some((id) => taken.has(id)));
  return [...choices.filter((t) => t.manager), ...choices.filter((t) => !t.manager)];
}

/**
 * What the chosen chats are in teams: the members among them, sub-managers
 * included, who leave their teams, and the managers in no team, whose teams
 * releasing dissolves. A sub-manager that leaves keeps its own team.
 */
export function inTeams(state: Pick<ChatState, "topics">, chosen: Iterable<string>): { members: Topic[]; managers: Topic[] } {
  const topics = [...chosen].map((id) => state.topics[id]).filter(selectable);
  const inTeam = (t: Topic) => managersOf(state, t.id).length > 0;
  return { members: topics.filter(inTeam), managers: topics.filter((t) => t.manager && !inTeam(t)) };
}

/** The chats from `anchor` to `target` in list order, both included; just `target` when either is not listed. */
export function between(order: string[], anchor: string | undefined, target: string): string[] {
  const from = anchor === undefined ? -1 : order.indexOf(anchor);
  const to = order.indexOf(target);
  if (from < 0 || to < 0) return [target];
  return order.slice(Math.min(from, to), Math.max(from, to) + 1);
}

/** "1 agent", "3 agents". */
export function count(n: number, noun: string): string {
  return `${n} ${noun}${n === 1 ? "" : "s"}`;
}

/** A manager's team as its row shows it: how many are listed beneath it, each member's state in team order, and what folding hides. */
export interface TeamFold {
  /** Chats listed beneath the manager, at any depth, each once: what folding hides. */
  members: number;
  /** Each member's state, in the team's listed order. */
  states: AgentState[];
  /** Its team is hidden beneath it, sub-managers' teams included. */
  folded: boolean;
}

/**
 * The rows with everything beneath folded managers left out, and each shown
 * manager's team. Only a manager with chats beneath it has a team to fold; a
 * sub-manager's fold hides its own team, its manager's the whole subtree.
 */
export function foldTeams<R extends { topic: { id: string; state: AgentState }; depth: number }>(rows: readonly R[], folded: readonly string[]): { rows: R[]; teams: Map<string, TeamFold> } {
  const shown: R[] = [];
  const found = new Map<string, TeamFold>();
  let hiddenBelow: number | undefined;
  rows.forEach((lead, index) => {
    if (hiddenBelow !== undefined && lead.depth > hiddenBelow) return;
    hiddenBelow = undefined;
    shown.push(lead);
    let end = index + 1;
    while (end < rows.length && rows[end].depth > lead.depth) end++;
    // Each member once, though listed beneath two of its managers.
    const members = [...new Map(rows.slice(index + 1, end).map((m) => [m.topic.id, m])).values()];
    if (!members.length) return;
    const fold = folded.includes(lead.topic.id);
    const states = members.map((m) => m.topic.state);
    found.set(lead.topic.id, { members: members.length, states, folded: fold });
    if (fold) hiddenBelow = lead.depth;
  });
  return { rows: shown, teams: found };
}

/**
 * The folded teams with `manager`'s flipped, keeping only managers `known`
 * still has, so chats long gone do not pile up in storage.
 */
export function toggleFold(folded: readonly string[], manager: string, known: (id: string) => boolean = () => true): string[] {
  const kept = folded.filter((id) => id !== manager && known(id));
  return folded.includes(manager) ? kept : [...kept, manager];
}

// MARK: Tags

/** How much of a manager's name a member's tag shows before it ends in `…`. */
export const MEMBER_TAG_LENGTH = 24;

/** A name cut to `length` characters, ending in `…` when cut, as the kit cuts team tags. */
export function clip(name: string, length = MEMBER_TAG_LENGTH): string {
  const key = `${length}|${name}`;
  let clipped = clips.get(key);
  if (clipped === undefined) {
    if (clips.size >= 1024) clips.clear();
    clipped = teamShortened(name, length);
    clips.set(key, clipped);
  }
  return clipped;
}

/** Tags by name and length: rows draw them often. */
const clips = new Map<string, string>();

/** What a member's tag reads after its glyph, as the kit words it: `also`, the first two managers, then `+N`. */
export function memberNames(names: string[], also: boolean, length = MEMBER_TAG_LENGTH): string {
  return teamMemberNames(names, also, length);
}

/** What a member's tag says aloud, every manager named. */
export function memberSpoken(names: string[], also: boolean): string {
  return teamMemberSpoken(names, also);
}

/** A manager a member's tag names: its chat and its current title, clipped. */
export interface MemberTagOf {
  id: string;
  name: string;
}

/**
 * The managers a member's tags name, oldest first, wherever the member is not
 * drawn beneath them: every one but `under`, the manager its row is listed
 * beneath. Only managers known here, never the Master; never a guess.
 */
export function memberTags(state: Pick<ChatState, "topics">, topic: string | undefined, under?: string): MemberTagOf[] {
  const member = topic ? state.topics[topic] : undefined;
  if (!member || member.master) return [];
  return managersOf(state, member.id)
    .filter((id) => id !== under && !state.topics[id].master)
    .map((id) => ({ id, name: clip(state.topics[id].title) }))
    .filter((tag) => !!tag.name);
}

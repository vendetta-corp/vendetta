// Managers and their teams: what the owner can select, and who can take a selection in.
import { type ChatState, type TreeRow, tree } from "./chatState";
import { type AgentState, type Topic, needsAttention } from "./models";

/** How many chats a manager's team has, wherever they are listed. */
export function teamSize(state: Pick<ChatState, "topics">, manager: string): number {
  let size = 0;
  for (const topic of Object.values(state.topics)) if (topic.managedBy === manager && topic.id !== manager) size++;
  return size;
}

/** Agents can be selected; the Master, the root over every team, never. */
export function selectable(topic: Topic | undefined): topic is Topic {
  return !!topic && !topic.master;
}

/** The deepest chain of managers `above` follows before it gives up, as a loop the worker never makes. */
const DEEPEST_CHAIN = 64;

/** A chat's managers, nearest first, as far as chats here know them; never past a loop. */
export function above(state: Pick<ChatState, "topics">, id: string): string[] {
  const chain: string[] = [];
  for (let at = state.topics[id]?.managedBy; at && at !== id && !chain.includes(at) && chain.length < DEEPEST_CHAIN; at = state.topics[at]?.managedBy) chain.push(at);
  return chain;
}

/**
 * Agents that can take the chosen chats into their team, in list order, managers
 * first: neither the Master, one of the chosen, nor one in a chosen chat's team at
 * any depth, which would make a loop.
 */
export function managerChoices(state: ChatState, chosen: Iterable<string>): Topic[] {
  const taken = new Set(chosen);
  const listed = tree(state).sections.flatMap((section) => section.topics);
  const choices = listed.filter((topic) => selectable(topic) && !taken.has(topic.id) && !above(state, topic.id).some((id) => taken.has(id)));
  return [...choices.filter((t) => t.manager), ...choices.filter((t) => !t.manager)];
}

/**
 * What the chosen chats are in teams: the members among them, sub-managers
 * included, who leave their teams, and the managers in no team, whose teams
 * releasing dissolves. A sub-manager that leaves keeps its own team.
 */
export function inTeams(state: Pick<ChatState, "topics">, chosen: Iterable<string>): { members: Topic[]; managers: Topic[] } {
  const topics = [...chosen].map((id) => state.topics[id]).filter(selectable);
  const inTeam = (t: Topic) => !!t.managedBy && !!state.topics[t.managedBy];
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

/** A manager's team as its row shows it: how many are listed beneath it, and what folding hides. */
export interface TeamFold {
  /** Chats listed beneath the manager, at any depth: what folding hides. */
  members: number;
  /** Its team is hidden beneath it, sub-managers' teams included. */
  folded: boolean;
  /** Hidden chats needing the owner: a question or an approval. */
  attention: number;
  /** The most urgent state among the hidden chats needing the owner: approval before question. */
  urgent?: AgentState;
}

/**
 * The rows with everything beneath folded managers left out, and each shown
 * manager's team. Only a manager with chats beneath it has a team to fold; a
 * sub-manager's fold hides its own team, its manager's the whole subtree.
 */
export function foldTeams(rows: TreeRow[], folded: readonly string[]): { rows: TreeRow[]; teams: Map<string, TeamFold> } {
  const shown: TreeRow[] = [];
  const found = new Map<string, TeamFold>();
  let hiddenBelow: number | undefined;
  rows.forEach((lead, index) => {
    if (hiddenBelow !== undefined && lead.depth > hiddenBelow) return;
    hiddenBelow = undefined;
    shown.push(lead);
    let end = index + 1;
    while (end < rows.length && rows[end].depth > lead.depth) end++;
    const members = rows.slice(index + 1, end);
    if (!members.length) return;
    const fold = folded.includes(lead.topic.id);
    const asking = fold ? members.filter((m) => needsAttention(m.topic.state)) : [];
    const urgent = asking.some((m) => m.topic.state === "approval") ? "approval" : asking.length ? "question" : undefined;
    found.set(lead.topic.id, { members: members.length, folded: fold, attention: asking.length, ...(urgent ? { urgent } : {}) });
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

/** An agent wears the Manager tag wherever its name shows: it manages a team, and is not the Master. */
export function isManager(topic: Pick<Topic, "manager" | "master"> | undefined): boolean {
  return !!topic && topic.manager && !topic.master;
}

/** A name cut to `length` characters, ending in `…` when cut. */
export function clip(name: string, length = MEMBER_TAG_LENGTH): string {
  const chars = Array.from(name.trim());
  return chars.length > length ? `${chars.slice(0, length - 1).join("").trimEnd()}…` : chars.join("");
}

/**
 * The manager's name a member's tag shows, wherever the member is not drawn
 * beneath its manager: its current title, clipped. None when the chat is in no
 * team, or its manager is not known here; never a guess.
 */
export function memberTag(state: Pick<ChatState, "topics">, topic: string | undefined): string | undefined {
  const member = topic ? state.topics[topic] : undefined;
  if (!member || member.master || !member.managedBy || member.managedBy === member.id) return undefined;
  const manager = state.topics[member.managedBy];
  if (!manager || manager.master) return undefined;
  const name = clip(manager.title);
  return name || undefined;
}

/** A list row's member tag: none beneath its manager, which already says whose it is. */
export function rowMemberTag(state: Pick<ChatState, "topics">, row: TreeRow): string | undefined {
  return row.depth > 0 ? undefined : memberTag(state, row.topic.id);
}

// Managers and their teams: what the owner can select, and who can take a selection in.
import { type ChatState, type TreeRow, teams, tree } from "./chatState";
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

/**
 * Agents that can take the chosen chats into their team, in list order, managers
 * first: neither the Master, a member of a team, nor one of the chosen.
 */
export function managerChoices(state: ChatState, chosen: Iterable<string>): Topic[] {
  const taken = new Set(chosen);
  const listed = tree(state).sections.flatMap((section) => section.topics);
  const choices = listed.filter((topic) => selectable(topic) && !topic.managedBy && !taken.has(topic.id));
  return [...choices.filter((t) => t.manager), ...choices.filter((t) => !t.manager)];
}

/** What the chosen chats are in teams: the members among them, and the managers. */
export function inTeams(state: Pick<ChatState, "topics">, chosen: Iterable<string>): { members: Topic[]; managers: Topic[] } {
  const topics = [...chosen].map((id) => state.topics[id]).filter(selectable);
  return { members: topics.filter((t) => !!t.managedBy), managers: topics.filter((t) => t.manager) };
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

/** A manager's team as its row shows it: how many members are listed beneath it, and what folding hides. */
export interface TeamFold {
  /** Members listed beneath the manager. */
  members: number;
  /** Its members are hidden beneath it. */
  folded: boolean;
  /** Hidden members needing the owner: a question or an approval. */
  attention: number;
  /** The most urgent state among the hidden members needing the owner: approval before question. */
  urgent?: AgentState;
}

/**
 * The rows with the members of folded teams left out, and each listed manager's
 * team. Only a manager with members beneath it has a team to fold.
 */
export function foldTeams(rows: TreeRow[], folded: readonly string[]): { rows: TreeRow[]; teams: Map<string, TeamFold> } {
  const shown: TreeRow[] = [];
  const found = new Map<string, TeamFold>();
  for (const [lead, ...members] of teams(rows)) {
    if (!members.length) {
      shown.push(lead);
      continue;
    }
    const fold = folded.includes(lead.topic.id);
    const asking = fold ? members.filter((m) => needsAttention(m.topic.state)) : [];
    const urgent = asking.some((m) => m.topic.state === "approval") ? "approval" : asking.length ? "question" : undefined;
    found.set(lead.topic.id, { members: members.length, folded: fold, attention: asking.length, ...(urgent ? { urgent } : {}) });
    shown.push(lead, ...(fold ? [] : members));
  }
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

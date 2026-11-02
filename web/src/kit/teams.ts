// Managers and their teams: what the owner can select, and who can take a selection in.
import { type ChatState, tree } from "./chatState";
import type { Topic } from "./models";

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

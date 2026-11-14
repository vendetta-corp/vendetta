// Managers and their teams: what the owner can select, and who can take a selection in.
import { type ChatState, type TreeRow, rowManager, tree } from "./chatState";
import { type AgentState, type Topic, needsAttention } from "./models";
import { teamMemberNames, teamMemberSpoken, teamShortened } from "./rust";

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

/**
 * Agents that can take the chosen chats into their team, in list order, managers
 * first: neither the Master, one of the chosen, one already managing every one
 * of them, nor one in a chosen chat's team at any depth, which would make a loop.
 */
export function managerChoices(state: ChatState, chosen: Iterable<string>): Topic[] {
  const taken = new Set(chosen);
  const seen = new Set<string>();
  // A member of several managers is listed beneath each: once here.
  const listed = tree(state).sections.flatMap((section) => section.topics).filter((t) => !seen.has(t.id) && !!seen.add(t.id));
  const managesAll = (id: string) => [...taken].every((member) => state.topics[member]?.managers?.includes(id));
  const choices = listed.filter((topic) => selectable(topic) && !taken.has(topic.id) && !managesAll(topic.id) && !above(state, topic.id).some((id) => taken.has(id)));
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

/** A name cut to `length` characters, ending in `…` when cut, as the kit cuts team tags. */
export function clip(name: string, length = MEMBER_TAG_LENGTH): string {
  return teamShortened(name, length);
}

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

/** The first of a member's tags, where only one shows; none when it is in no team. */
export function memberTag(state: Pick<ChatState, "topics">, topic: string | undefined): string | undefined {
  return memberTags(state, topic)[0]?.name;
}

/** A list row's member tags: every manager but the one it is listed beneath, which already says whose it is. */
export function rowMemberTags(state: Pick<ChatState, "topics">, row: TreeRow): MemberTagOf[] {
  return memberTags(state, row.topic.id, rowManager(row));
}

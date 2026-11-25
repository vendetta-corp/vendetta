// The projects view: one row per project, its agents counted by state, as the
// terminal chooser's projects view counts them.
import { type ChatState, type Tree, type TreeRow, type TreeSection, matchingRows as kitMatchingRows, unread } from "./chatState";
import type { AgentState } from "./models";
import * as kit from "./rust";
import { CHATS } from "./constants";
import { type ProjectFile, fileView } from "./projectFiles";
import { type HistoryEntry, entryProject } from "./support";

/** The states a project row counts, in the order it shows them: what needs the owner first. */
export const COUNTED_STATES = ["approval", "question", "running", "starting", "team_working", "idle", "unknown"] as const satisfies readonly AgentState[];

export type CountedState = (typeof COUNTED_STATES)[number];

export interface ProjectSummary {
  /** The project's name, as the tree titles its section. */
  name: string;
  /** Its section of the tree, all its chats included; none for a project only history knows. */
  section?: TreeSection;
  /** Its live agents by state; a state it has none in is left out. */
  counts: Partial<Record<CountedState, number>>;
  /** Its exited conversations: exited chats, and history's exited conversations without a chat here. */
  exited: number;
  /** Unread messages across its chats that are not muted, as Vendetta's own badge counts them. */
  unread: number;
  /** Agents waiting on the owner: a question or an approval. */
  attention: number;
  /** What its vendetta.toml needs from the owner: trust, a fix, or approving what it added. */
  fileNeed?: FileNeed;
}

export type FileNeed = "trust" | "invalid" | "approval";

/** The most pressing need among a project's files: trust first, then a broken file, then approvals. */
export function fileNeed(files: readonly ProjectFile[], project: string): FileNeed | undefined {
  const needs = files.filter((f) => f.project === project).flatMap((f) => fileView(f)?.need ?? []);
  return needs.length ? (kit.filesMostPressing(needs) as FileNeed | undefined) : undefined;
}

/** A need's tag beside a project's name. */
export const fileNeedTag = (need: FileNeed): string => kit.fileNeedWords(need)[0] ?? "";

/** What a screen reader says of a need's tag. */
export const fileNeedSpoken = (need: FileNeed): string => kit.fileNeedWords(need)[1] ?? "";

/** A section's chats counted, with history's exited conversations for the same project that it does not list. */
export function summarize(state: ChatState, name: string, section: TreeSection | undefined, history: readonly HistoryEntry[] = []): ProjectSummary {
  const counts: Partial<Record<CountedState, number>> = {};
  let exited = 0;
  let unreadCount = 0;
  const listed = new Set<string>();
  for (const topic of section?.topics ?? []) {
    listed.add(topic.id);
    if (!topic.muted) unreadCount += unread(state, topic.id);
    if (topic.state === "exited") exited++;
    else counts[topic.state] = (counts[topic.state] ?? 0) + 1;
  }
  for (const entry of history) {
    if (!entry.exited || entryProject(entry) !== name) continue;
    // A conversation with a chat counts once, as its chat; a chat listed under a manager elsewhere counts there.
    if (entry.topic && (listed.has(entry.topic) || state.topics[entry.topic])) continue;
    exited++;
  }
  return { name, ...(section ? { section } : {}), counts, exited, unread: unreadCount, attention: (counts.approval ?? 0) + (counts.question ?? 0) };
}

/**
 * Every project, in the tree's order (Chats, then pinned, then most recent activity),
 * then projects only history knows, with exited conversations, most recently
 * active first. `tree` should list exited chats, so their projects count them.
 */
export function projectSummaries(state: ChatState, tree: Tree, history: readonly HistoryEntry[] = [], files: readonly ProjectFile[] = []): ProjectSummary[] {
  // Chats is always one, listed first: the Master's past conversations and every chat's are there.
  const known = new Set([CHATS, ...tree.sections.map((section) => section.title)]);
  const listed = tree.sections.map((section) => summarize(state, section.title, section, history));
  const latest = new Map<string, number>();
  for (const entry of history) {
    // A shared project's conversations go with its section, titled with its sharer.
    const project = entryProject(entry);
    if (!entry.exited || known.has(project) || !entry.project) continue;
    if (entry.topic && state.topics[entry.topic]) continue;
    latest.set(project, Math.max(latest.get(project) ?? 0, entry.updatedMs));
  }
  const elsewhere = [...latest.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([name]) => summarize(state, name, undefined, history));
  // A project only its vendetta.toml names, such as one waiting for trust, comes last.
  const shown = new Set([...known, ...latest.keys()]);
  const declaredOnly = [...new Set(files.map((f) => f.project))].filter((name) => !shown.has(name)).map((name) => summarize(state, name, undefined, history));
  return [...listed, ...elsewhere, ...declaredOnly].map((p) => {
    const need = fileNeed(files, p.name);
    return need ? { ...p, fileNeed: need } : p;
  });
}

/** Projects whose name has the query in it, any case. */
export function matchingProjects(projects: readonly ProjectSummary[], query: string): ProjectSummary[] {
  const q = query.trim().toLowerCase();
  return q ? projects.filter((p) => p.name.toLowerCase().includes(q)) : [...projects];
}

/** Whether a name holds the query, any case; an empty query holds every name. */
export function nameMatches(title: string, query: string): boolean {
  return kit.treeTitleMatches(title, query);
}

/**
 * The rows whose names hold the query, as a project's page searches them: a
 * manager that matches keeps its whole team, one that does not stays above
 * those of its members, at any depth, that match.
 */
export function matchingRows(rows: readonly TreeRow[], query: string): TreeRow[] {
  return kitMatchingRows(rows, query);
}

/** What a project's counts say, for a screen reader: "2 running, 1 question waiting, 3 exited". */
export function countsLabel(summary: Pick<ProjectSummary, "counts" | "exited">, labels: Record<AgentState, string>): string {
  const parts = COUNTED_STATES.filter((s) => summary.counts[s]).map((s) => `${summary.counts[s]} ${labels[s].replace(/…$/, "").toLowerCase()}`);
  if (summary.exited) parts.push(`${summary.exited} exited`);
  return parts.join(", ") || "No agents";
}

// Per-project agent state counts, home order, and vendetta.toml status.
import { type ChatState, type Tree, type TreeSection, tree as chatTree } from "./chatState";
import { type AgentState, countedState } from "./models";
import { COUNTED_ORDER } from "./rowLook";
import * as kit from "./rust";
import { type ProjectFile, fileView } from "./projectFiles";
import { type HistoryEntry, entryProject } from "./support";

/** The states a project row counts, in the order it shows them: what needs the owner first. */
export const COUNTED_STATES = COUNTED_ORDER.filter((s) => s !== "exited") as CountedState[];

export type CountedState = Exclude<AgentState, "exited">;

export interface ProjectSummary {
  /** The project's name, as the tree titles its section. */
  name: string;
  /** Its section of the tree, all its chats included; none for a project only history knows. */
  section?: TreeSection;
  /** Its live agents by state; a state it has none in is left out. */
  counts: Partial<Record<CountedState, number>>;
  /** Its exited conversations: exited chats, and history's exited conversations whose chat no list holds. */
  exited: number;
  /** What a screen reader says of its counts: "2 working, 1 question waiting, 3 ended". */
  spoken: string;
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

type KitSummary = { counts: [CountedState, number][]; exited: number; spoken: string };

/**
 * Every project, in the tree's order, which is the server's, counted by the
 * kit (`chat_row::summary`): those only history or a project file knows are
 * sections too. `tree` should list exited chats, so their projects count
 * them; a conversation whose chat the app holds counts there.
 */
export function projectSummaries(state: Pick<ChatState, "topics">, tree: Tree, history: readonly HistoryEntry[] = [], files: readonly ProjectFile[] = []): ProjectSummary[] {
  const sections = tree.sections;
  const kits = JSON.parse(
    kit.projectSummaries(
      JSON.stringify({
        sections: sections.map((s) => [s.title, s.topics.map(countedState)]),
        ended: history.filter((e) => e.exited).map((e) => ({ project: entryProject(e), topic: e.topic })),
        held: [...new Set([...sections.flatMap((s) => s.topics.map((t) => t.id)), ...Object.keys(state.topics)])],
      }),
    ),
  ) as KitSummary[];
  return sections.map((section, i) => {
    const k = kits[i];
    const need = fileNeed(files, section.title);
    return { name: section.title, section, counts: Object.fromEntries(k.counts), exited: k.exited, spoken: k.spoken, ...(need ? { fileNeed: need } : {}) };
  });
}

/**
 * Every project home lists, in the server's order (docs/app-protocol.md, Chat
 * list), each section with every chat it has, exited ones included, each chat
 * once across the list.
 */
export function homeTree(state: ChatState): Tree {
  return chatTree(state, "", true, { once: true });
}

/** Whether a name holds the query, any case; an empty query holds every name. */
export function nameMatches(title: string, query: string): boolean {
  return kit.treeTitleMatches(title, query);
}

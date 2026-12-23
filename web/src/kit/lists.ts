// The chat list in sections, Snooze's choices, a row's right column and words, and where an agent runs, as the
// kit decides them (crates/kit/src/list_state.rs, snooze.rs, chat_row.rs, place.rs). The apps draw what these
// return and never sort.
import type { AgentState, SandboxState } from "./models";
import * as kit from "./rust";
import type * as Wire from "./wire";

export type SectionKind = "needs_you" | "review" | "working" | "snoozed" | "settled" | "project";

/** What the sections read of a chat this device holds. */
export interface StateChat {
  topic: string;
  state?: AgentState;
  /** Its final reply or another message waits unread. */
  unread?: boolean;
  /** Since when a question or approval waits, else since its last activity. */
  sinceMs?: number;
  snoozedUntilMs?: number;
  settled?: boolean;
  /** Its project's group, which names its project in By state. */
  group?: string;
  /** Muted: By state leaves it out unless an approval waits. */
  muted?: boolean;
}

export interface SectionRow {
  topic: string;
  depth: number;
  band: Wire.ListBand;
  managedBy?: string;
  elsewhere?: boolean;
  /** Its project's group; none for a chat in no project. */
  project?: string;
  /** Its project's name: By state writes it in faint text at the start of the row's second line. */
  projectName?: string;
}

export interface Section {
  /** The project's ID (By project), else the kind's name. */
  id: string;
  kind: SectionKind;
  title: string;
  /** Shown folded, with `count`, until opened: Snoozed and Settled. */
  folded: boolean;
  /** The chats it holds; `rows.length`. */
  count: number;
  /** By project: its most urgent state, what a collapsed project's header draws. */
  mark?: AgentState;
  rows: SectionRow[];
}

export interface Sections {
  /** The Master's chat, above every section. */
  master?: string;
  sections: Section[];
}

/** The list by state (Needs you, Review, Working, folded Snoozed and Settled) or by project (the tree, Needs you first). `list` is the server's, after `listView`. */
export function listSections(view: "state" | "project", list: Wire.ChatList, chats: StateChat[], nowMs: number): Sections {
  const text = kit.listSections(JSON.stringify({ view, list, chats, nowMs }));
  return text ? (JSON.parse(text) as Sections) : { sections: [] };
}

export interface SnoozeChoice {
  id: "hour" | "tonight" | "tomorrow" | "custom";
  title: string;
  /** When it comes back; none for `custom`, which the app asks for. */
  untilMs: number | null;
}

/** What Snooze offers at `nowMs` to an owner `offsetMin` minutes east of UTC. */
export function snoozeChoices(nowMs: number, offsetMin: number): SnoozeChoice[] {
  return JSON.parse(kit.snoozeChoices(JSON.stringify({ nowMs, offsetMin }))) as SnoozeChoice[];
}

/** A row's right column: how long it waited, then its changes or pull request. */
export interface RowRight {
  /** "now", "5m", "2h", "3d". */
  waited: string | null;
  /** `+14 −2`, or `#412` when it has a pull request. */
  git: string | null;
  /** The pull request's state, for its colour: merged and closed are quiet. */
  pull: Wire.PullState | null;
}

export function rowRight(sinceMs: number | undefined, nowMs: number, git: Wire.TopicGit | undefined): RowRight {
  const text = kit.rowRight(JSON.stringify({ sinceMs, nowMs, git }));
  return text ? (JSON.parse(text) as RowRight) : { waited: null, git: null, pull: null };
}

/** What asks the kit again only for facts not asked before: rows redraw often with the same ones. */
function kept<Facts, Said>(ask: (json: string) => string | undefined, none: Said): (facts: Facts) => Said {
  const said = new Map<string, Said>();
  return (facts) => {
    const key = JSON.stringify(facts);
    let found = said.get(key);
    if (found === undefined) {
      if (said.size >= 1024) said.clear();
      const text = ask(key);
      found = text ? (JSON.parse(text) as Said) : none;
      said.set(key, found);
    }
    return found;
  };
}

/** A tool call as the message box names it: its tool, and the command or file. */
export interface CallFacts {
  name: string;
  detail?: string;
}

export interface WordFacts {
  state?: AgentState;
  /** What it asks while it waits on the owner (`chatState.asking`). */
  preview?: string;
  resetsMs?: number;
  nowMs: number;
  /** The states of everyone in its team, at any depth. */
  team?: AgentState[];
  subagents?: number;
  master?: boolean;
  unread?: boolean;
  /** Its agent is starting, or failed to. */
  starting?: boolean;
  /** Settled, or snoozed until later. */
  putAway?: boolean;
}

export interface RowWords {
  /** What it waits for: "Where should the HUD anchor?", "Wants to run git push origin main". */
  ask?: string | null;
  /** "2 of 4 working", "1 needs you". */
  team?: { text: string; tone: string } | null;
  /** "3 subagents". */
  subagents?: string | null;
  /** A finished chat's last words, while they are unread. */
  last?: string;
  /** Put away or over: its name alone. */
  rests?: boolean;
}

/** What a row says beside its title. */
export const rowWords = kept<WordFacts, RowWords>(kit.rowWords, {});

export interface PlaceFacts {
  host?: string;
  /** The host can't be reached. */
  away?: boolean;
  sandbox?: string;
  sandboxState?: SandboxState;
  /** The computer or cluster the sandbox is on, where that is not the host. */
  sandboxHost?: string;
  project?: string;
  /** Whose project it is, in one shared with this person. */
  sharedBy?: string;
  branch?: string;
  manager?: string;
}

export interface PlacePart {
  kind: "host" | "sandbox" | "project" | "branch" | "manager";
  /** All of it: "garden stopped on lab". */
  text: string;
  /** Its name alone, the state it is in, and what a sandbox is on. */
  name: string;
  word?: string;
  on?: string;
  /** It says something is wrong: an unreachable host, a stopped sandbox. */
  down?: boolean;
}

/** Where an agent runs and on what: "arch · vendetta · fix-login". */
export const placeLine = kept<PlaceFacts, PlacePart[]>(kit.placeLine, []);

export interface PlaceFit {
  parts: readonly PlacePart[];
  room: number;
  /** How wide each letter is. */
  advances: Record<string, number>;
  /** How wide a sandbox's box is, with the gap after it. */
  box?: number;
  between?: string;
  /** A chat's title, over a message box that says the state too. */
  title?: boolean;
}

/** That line cut to the room it has. */
export const placeFit = kept<PlaceFit, PlacePart[]>(kit.placeFit, []);

export interface StripFacts {
  state?: AgentState;
  /** A card in the chat takes the answer it waits for (`chatState.asking` names its message). */
  asked?: boolean;
  /** Who shares it: an approval of its agent is theirs to give. */
  sharer?: string;
  /** Its host's name, when it can't be reached. */
  away?: string;
  sandbox?: string;
  sandboxState?: SandboxState;
  /** The host its sandbox is on, where that is not its computer. */
  sandboxHost?: string;
  /** Why it does not run, in the worker's words. */
  sandboxReason?: string;
  /** The plan's step in hand. */
  step?: string;
  /** The call in flight of a running turn. */
  call?: CallFacts;
  team?: AgentState[];
  jobs?: number;
  jobsSinceMs?: number;
  resetsMs?: number;
  sinceMs?: number;
  /** An ended conversation that a message can't start again. */
  over?: boolean;
  nowMs: number;
}

export interface StripLine {
  state: AgentState;
  text: string;
  /** Under it, on lines of its own: why its sandbox stopped, and what starts it. */
  why?: string;
  /** Counted up from here beside the text; none where the text says the time. */
  sinceMs?: number;
}

/** The line on a message box's top edge; none for an agent that is simply ready. */
export const stripLine = kept<StripFacts, StripLine | null>(kit.stripLine, null);

// What a chat's actions menus list, in sections, as the kit decides them (crates/kit/src/chat_menu.rs):
// on a chat row, in the overview, and on the board, where its window's menu puts the chat and a voice note first;
// in the open chat's bar; and as a row's swipe actions.
import * as kit from "./rust";
import { knownHarnesses } from "./harnesses";
import type { Topic } from "./models";

/** One of a chat's actions; a toggle names what it does now (`unpin`, `unmute`, …). */
export type ChatAction =
  | "open"
  | "voiceNote"
  | "interrupt"
  | "read"
  | "pin"
  | "unpin"
  | "mute"
  | "unmute"
  | "teamUpdatesOn"
  | "teamUpdatesOff"
  /** Only in `pending`: either team-updates item is waiting on Vendetta. */
  | "teamUpdates"
  | "snooze"
  | "unsnooze"
  | "settle"
  | "unsettle"
  | "keep"
  | "unkeep"
  | "ephemeral"
  | "notEphemeral"
  | "usage"
  | "terminal"
  | "voiceMode"
  | "rename"
  | "move"
  | "picture"
  | "removeFromManager"
  | "managers"
  | "teamChoices"
  | "stopManaging"
  | "start"
  | "retry"
  | "restart"
  | "goHeadless"
  | "goTerminal"
  | "pause"
  | "stop"
  | "delete"
  | "leaveGroup"
  | "takeBack"
  | "photos"
  | "refresh"
  | "search"
  | "agents"
  | "newInTeam"
  /** Where the plugins' items go. */
  | "plugins";

export interface ChatMenuItem {
  action: ChatAction;
  title: string;
  /** Stopping and deleting end the agent; both ask first. */
  destructive: boolean;
  enabled: boolean;
  /** Counted on the menu's button: a waiting update for Restart. */
  badge?: string | null;
  /** A toggle's state, for an action that is one. */
  checked?: boolean;
}

/** Where the menu shows and what the app knows beyond the chat. */
export interface ChatMenuContext {
  /** On the board: Open chat and a voice note first. */
  window?: boolean;
  /** Interrupt, where the agent's terminal shows. */
  interrupt?: boolean;
  /** Vendetta transcribes voice: voice notes. */
  voice?: boolean;
  /** Voice mode can talk with the chat. */
  voiceMode?: boolean;
  /** The chat, or a manager's team at any depth, has something unread. */
  unread?: boolean;
  /** Its agent is out of reach (`outOfReach`): read-only. */
  unreachable?: boolean;
  /** Its computer is what is out of reach (`unreachableWorker`): a Delete waits for it. */
  hostAway?: boolean;
  /** The owner pinned its agent. */
  pinned?: boolean;
  /** The manager the row is drawn beneath. */
  under?: string;
  /** Actions on their way to the server. */
  pending?: ChatAction[];
  /** The bar's chat is the root chat, with no agent. */
  root?: boolean;
  /** Its harness supports moving and at least one other linked computer exists. */
  canMove?: boolean;
  /** The chat's harness declares `headless`. */
  harnessHeadless?: boolean;
  /** The server's `agents restart` takes `headless`. */
  restartHeadless?: boolean;
}

/** Which menu: a row's (the default), the open chat's bar, or a row's swipes (leading, then trailing). */
export type ChatMenuKind = "row" | "bar" | "swipes";

/** The chat's menu in sections, a rule between each, as the kit reads the chat (none for the root chat); `names` are its managers' titles. */
export function chatMenu(topic: Topic | undefined, context: ChatMenuContext, names: Record<string, string> = {}, kind: ChatMenuKind = "row"): ChatMenuItem[][] {
  const full = context.harnessHeadless === undefined && topic?.provider
    ? { ...context, harnessHeadless: kit.harnessSupportsHeadless(knownHarnesses(), topic.provider) }
    : context;
  return JSON.parse(kit.chatMenu(kind, topic && JSON.stringify(topic), JSON.stringify(full), JSON.stringify(names))) as ChatMenuItem[][];
}

/** The manager whose team Remove from manager leaves, for a row drawn beneath `under`: that one, else its only one; none for every team. */
export function chatLeaving(topic: Topic, under: string | undefined): string | undefined {
  return kit.chatLeaving(JSON.stringify(topic), under) ?? undefined;
}

/** Whether the open chat's bar offers Restart now: the owner's own agent, live, in reach, not starting or stopping. */
export function restartOffered(topic: Topic, unreachable: boolean): boolean {
  return kit.chatRestartOffered(JSON.stringify(topic), unreachable);
}

/** Whether an agent's details offer another login, on a server whose restart takes one (`restartLogin`). */
export function loginOffered(topic: Topic, unreachable: boolean, restartLogin: boolean): boolean {
  return kit.chatLoginOffered(JSON.stringify(topic), unreachable, restartLogin);
}

// What a chat's actions menu lists, in order: on a chat row, in the overview,
// and on the board, where its window's menu puts the chat and a voice note first.

/** One of a chat's actions. */
export type ChatAction =
  | "open"
  | "voice"
  | "interrupt"
  | "pin"
  | "mute"
  | "keep"
  | "ephemeral"
  | "read"
  | "usage"
  | "terminal"
  | "voiceMode"
  | "rename"
  | "picture"
  | "managers"
  | "removeFromManager"
  | "teamChoices"
  | "stopManaging"
  | "start"
  | "restart"
  | "stop"
  | "delete";

import { type ChatAction as ChatActionOfShare, type SharedFrom, allows } from "./sharing";

/** A rule between groups of actions. */
export const RULE = "-";

export interface ChatMenuOptions {
  /** On the board: Open chat and a voice note first. */
  window?: boolean;
  /** Interrupt, which ends the turn where the agent's terminal shows. */
  interrupt?: boolean;
  /** Whether the chat has unread messages to mark as read. */
  unread?: boolean;
  /** Master's chat, which is never renamed, kept, or deleted. */
  master?: boolean;
  /** Whether the agent is still there to stop. */
  live?: boolean;
  /** In a manager's team, which it can leave. Any agent but the Master and a declared one can have its managers changed. */
  member?: boolean;
  /** Manages a team: what its agents run on can change, and, in no team itself, it can stop managing. A sub-manager that leaves its team keeps its own. */
  manager?: boolean;
  /** Vendetta transcribes voice, so voice notes and voice mode are offered. */
  voice?: boolean;
  /**
   * Its project's vendetta.toml declares it: the file names it and places it in
   * its team, so it is never renamed or removed from its manager here; a stop pauses it.
   */
  declared?: boolean;
  /** A declared agent paused or failed, which Start starts again. */
  startable?: boolean;
  /** Another person shares it: only what the role allows, and nothing of the sharer's own. */
  shared?: SharedFrom;
  /** Simple mode: what a chat needs, without pins, keeping, status, usage, terminals, pictures, voice mode, or teams. */
  simple?: boolean;
  /** The agent works on a turn (running or starting): in Simple, only then can it be stopped. */
  working?: boolean;
  /** A new agent starts (`Topic.start`): it takes nothing yet and cannot be stopped; it can be deleted. */
  starting?: boolean;
  /** Its worker is out of reach: the chat is read-only, and nothing changes it. */
  unreachable?: boolean;
}

/** What a chat offers none of while its agent starts, as iOS's `ChatMenu.startingHidden`. */
/** What a read-only chat keeps while its worker is out of reach: reading it, and the owner's own pin, mute, and read marker. */
export const UNREACHABLE_KEPT: ReadonlySet<ChatAction> = new Set<ChatAction>(["open", "pin", "mute", "read", "usage"]);

export const STARTING_HIDDEN: ReadonlySet<ChatAction> = new Set<ChatAction>(["interrupt", "voice", "restart", "stop"]);

/** What Simple mode's menus keep: opening it, a voice note, muting, marking it read, renaming, starting, stopping, and deleting. */
const SIMPLE: ReadonlySet<ChatAction> = new Set<ChatAction>(["open", "voice", "mute", "read", "rename", "start", "stop", "delete"]);

/** Rules only between what is left, none first or last or twice. */
const tidy = (actions: (ChatAction | typeof RULE)[]) => {
  const kept = actions.filter((action, i) => action !== RULE || (i > 0 && actions[i - 1] !== RULE && i < actions.length - 1));
  while (kept.at(-1) === RULE) kept.pop();
  while (kept[0] === RULE) kept.shift();
  return kept;
};

/** What a shared chat's menu keeps: reading it, this person's own pin and mute, and what a Collaborator may do. */
const SHARED: Record<ChatAction, ChatActionOfShare | "always" | "never"> = {
  open: "always",
  voice: "send",
  interrupt: "interrupt",
  pin: "always",
  mute: "always",
  keep: "never",
  ephemeral: "never",
  read: "always",
  usage: "always",
  terminal: "always",
  voiceMode: "send",
  rename: "never",
  picture: "never",
  managers: "never",
  removeFromManager: "never",
  teamChoices: "never",
  stopManaging: "never",
  start: "never",
  restart: "never",
  stop: "never",
  delete: "never",
};

/** The chat's actions in its menu's order, with rules between their groups; each action once. */
export function chatMenu(options: ChatMenuOptions): (ChatAction | typeof RULE)[] {
  let actions = menuActions(options);
  if (options.voice === false) actions = actions.filter((action) => action !== "voice" && action !== "voiceMode");
  const shared = options.shared;
  if (shared) {
    actions = actions.filter((action) => {
      if (action === RULE) return true;
      const need = SHARED[action];
      return need === "always" || (need !== "never" && allows(shared, need));
    });
    // Rules only between what is left.
    actions = actions.filter((action, i) => action !== RULE || (i > 0 && actions[i - 1] !== RULE && i < actions.length - 1));
    while (actions.at(-1) === RULE) actions.pop();
  }
  // Simple never says whether an agent runs: Stop is there only while it works, as in the composer.
  if (options.simple) actions = tidy(actions.filter((action) => action === RULE || (SIMPLE.has(action) && (action !== "stop" || !!options.working))));
  if (options.starting) actions = tidy(actions.filter((action) => action === RULE || !STARTING_HIDDEN.has(action)));
  if (options.unreachable) actions = tidy(actions.filter((action) => action === RULE || UNREACHABLE_KEPT.has(action)));
  // An ended Master's menu has nothing after its last rule.
  return tidy(actions);
}

function menuActions({ window = false, interrupt = false, unread = false, master = false, live = true, member = false, manager = false, declared = false, startable = false }: ChatMenuOptions): (ChatAction | typeof RULE)[] {
  // The Master is never in a team; a declared agent's team is its file's.
  const team: (ChatAction | typeof RULE)[] = master ? [] : [...(member && !declared ? (["removeFromManager"] as const) : []), ...(manager ? (member || declared ? (["teamChoices"] as const) : (["teamChoices", "stopManaging"] as const)) : [])];
  if (team.length) team.unshift(RULE);
  return [
    ...(window ? (["open", "voice", RULE] as const) : []),
    ...(interrupt ? (["interrupt", RULE] as const) : []),
    ...(window ? [] : (["voice"] as const)),
    "pin",
    "mute",
    // Auto-delete never removes the Master, so it is never kept.
    ...(master ? [] : (["keep"] as const)),
    // Ephemeral goes once idle; never the Master or an agent its project's file declares.
    ...(master || declared ? [] : (["ephemeral"] as const)),
    ...(unread ? (["read"] as const) : []),
    RULE,
    "usage",
    "terminal",
    "voiceMode",
    ...(master || declared ? [] : (["rename"] as const)),
    "picture",
    // After Change Picture…, as on iOS: never the Master's, nor a declared agent's, whose file names its managers.
    ...(master || declared ? [] : (["managers"] as const)),
    ...team,
    RULE,
    ...(declared && startable ? (["start"] as const) : []),
    // Restart resumes the conversation on the harness build a launch starts now.
    ...(live ? (["restart", "stop"] as const) : []),
    ...(master ? [] : (["delete"] as const)),
  ];
}

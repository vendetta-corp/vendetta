// Command mode's priority cards: every open question and approval the command
// feed covers and what is said of each, as the kit gives them
// (crates/kit/src/command.rs).
import type { ApprovalCard } from "../kit/approval";
import * as chat from "../kit/chatState";
import type { Choice } from "../kit/models";

export interface PriorityCard {
  kind: "question" | "approval";
  /** The agent's chat. */
  topic: string;
  /** The message holding the question's or the dialog's buttons. */
  message: string;
  ts: number;
  /** The agent's title. */
  title: string;
  /** What it asks: "Wants to run a command" over an approval's `call`. */
  text: string;
  /** The same with the agent's name before it. */
  headline: string;
  tool?: string;
  /** An approval's call, as its chat's card shows it. */
  call?: ApprovalCard;
  /** Its arguments in one line, as an answer by voice reads them back. */
  code?: string;
  /** An approval's Allow once and Deny buttons, Allow only where `call` shows all of it; a question's options when one press answers it. */
  allow?: Choice;
  deny?: Choice;
  options: Choice[];
  /** What is said when it arrives. */
  announcement: string;
  /** Who asks, in a sentence: its title, "subagent “Link check” of Release notes". */
  who: string;
  /** Another approval of the same chat waits: no name or key tells the two apart. */
  beside?: boolean;
}

/**
 * The hosts out of reach, by ID, whose agents would not hear an answer given here: one string, so it compares by value.
 */
export function awayHosts(state: chat.ChatState, endpoints: { workerUnreachable(worker: string | undefined): boolean } | undefined): string {
  const hosts = new Set(Object.values(state.topics).flatMap((topic) => topic.worker?.id ?? []));
  return [...hosts]
    .filter((host) => endpoints?.workerUnreachable(host))
    .sort()
    .join(" ");
}

const ids = (away: string): string[] => (away ? away.split(" ") : []);

const memo = new WeakMap<chat.ChatState, { away: string; json: string; cards: PriorityCard[] }>();

function cardsOf(state: chat.ChatState, away: string): { json: string; cards: PriorityCard[] } {
  const known = memo.get(state);
  if (known?.away === away) return known;
  const json = chat.priorityCardsJson(state, ids(away));
  const out = { away, json, cards: JSON.parse(json) as PriorityCard[] };
  memo.set(state, out);
  return out;
}

/**
 * Every open question and approval the feed covers that can be answered from here, newest first: one question per agent,
 * its newest. `away`: `awayHosts`.
 */
export function priorityCards(state: chat.ChatState, away: string): PriorityCard[] {
  return cardsOf(state, away).cards;
}

/** The same, as the kit's line takes them. */
export function priorityCardsJson(state: chat.ChatState, away: string): string {
  return cardsOf(state, away).json;
}

/** The cards of every agent, a team's members too: what the owner can answer where it shows. */
export function openCards(state: chat.ChatState, away: string): PriorityCard[] {
  return JSON.parse(chat.openCardsJson(state, ids(away))) as PriorityCard[];
}

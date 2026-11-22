// Command mode's priority cards: every open question and approval the command
// feed covers, what is said of each, and what an answer by voice reads back.
import { cardOf } from "../kit/approval";
import * as chat from "../kit/chatState";
import type { Choice, Message, Topic } from "../kit/models";
import { questionCard } from "../kit/question";

export interface PriorityCard {
  kind: "question" | "approval";
  /** The agent's chat. */
  topic: string;
  /** The message holding the question's or the dialog's buttons. */
  message: string;
  ts: number;
  /** The agent's title. */
  title: string;
  /** What it asks; for an approval, the call's title. */
  text: string;
  tool?: string;
  /** The command or other argument, one line. */
  code?: string;
  /** An approval's Allow once and Deny buttons; a question's options when one press answers it. */
  allow?: Choice;
  deny?: Choice;
  options: Choice[];
}

/**
 * The feed's rule, as the worker's: questions of agents with no manager and of
 * managers, and every agent's approvals; never the Master's.
 */
export function covered(topic: Topic, kind: PriorityCard["kind"]): boolean {
  if (topic.master || topic.state === "exited") return false;
  return kind === "approval" || !topic.managers?.length || topic.manager;
}

const oneLine = (text: string) => text.replace(/\s+/g, " ").trim();

/** At most `limit` characters, cut at a word, with an ellipsis. */
export function clip(text: string, limit: number): string {
  const line = oneLine(text);
  if (line.length <= limit) return line;
  const cut = line.slice(0, limit);
  const at = cut.lastIndexOf(" ");
  return `${(at > limit / 2 ? cut.slice(0, at) : cut).replace(/[\s,.;:]+$/, "")}…`;
}

function approvalOf(topic: Topic, message: Message): PriorityCard | undefined {
  const card = cardOf(message.approval);
  if (!card?.open || !message.buttons.length) return undefined;
  const buttons = message.buttons.flat();
  const deny = buttons.find((b) => b.role === "destructive" || b.role === "cancel" || /^deny/i.test(b.text));
  const allow = buttons.find((b) => b !== deny && /allow/i.test(b.text)) ?? buttons.find((b) => b !== deny);
  return {
    kind: "approval",
    topic: topic.id,
    message: message.id,
    ts: message.ts,
    title: topic.title,
    text: card.title,
    tool: card.tool,
    code: card.code ? oneLine(card.code) : card.path ?? undefined,
    allow,
    deny,
    options: [],
  };
}

function questionOf(topic: Topic, message: Message): PriorityCard | undefined {
  if (message.format !== "question" || message.question?.resolved) return undefined;
  const card = questionCard(message);
  if (!card) return undefined;
  return {
    kind: "question",
    topic: topic.id,
    message: message.id,
    ts: message.ts,
    title: topic.title,
    text: oneLine(card.prompt),
    options: card.submitsOnPick ? card.options.map((o) => ({ ...o.button, text: o.label })) : [],
  };
}

const memo = new WeakMap<chat.ChatState, PriorityCard[]>();

/** Every open question and approval the feed covers, newest first: one question per agent, its newest. */
export function priorityCards(state: chat.ChatState): PriorityCard[] {
  const known = memo.get(state);
  if (known) return known;
  const out: PriorityCard[] = [];
  for (const topic of Object.values(state.topics)) {
    const list = state.messages[chat.key(topic.id)] ?? [];
    let asked = false;
    for (let i = list.length - 1; i >= 0; i--) {
      const message = list[i];
      if (message.from !== "agent") continue;
      if (message.approval) {
        const card = covered(topic, "approval") ? approvalOf(topic, message) : undefined;
        if (card) out.push(card);
      } else if (!asked && message.question && covered(topic, "question")) {
        const card = questionOf(topic, message);
        if (card) {
          out.push(card);
          asked = true;
        }
      }
    }
  }
  out.sort((a, b) => b.ts - a.ts);
  memo.set(state, out);
  return out;
}

/** What is said when a card arrives. */
export function announcement(card: PriorityCard): string {
  if (card.kind === "question") return `${card.title} asks: ${clip(card.text, 220)}`;
  const what = card.code ? `${card.tool}: ${clip(card.code, 80)}` : `${card.tool}, ${clip(card.text, 80)}`;
  return `${card.title} wants to run ${what}. Say allow or deny.`;
}

/** What an answer by voice reads back before it goes: "Allowing Bash: git push… for Release notes". */
export function readBack(card: PriorityCard, allow: boolean): string {
  const what = card.code ? `${card.tool}: ${clip(card.code, 32)}` : card.tool ?? "it";
  return `${allow ? "Allowing" : "Denying"} ${what} for ${card.title}. Say cancel to stop.`;
}

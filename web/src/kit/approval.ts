// A provider's permission dialog as the chat's card shows it, from the shared kit.
import type { Message, ToolKind } from "./models";
import { answerableNote as kitAnswerableNote, approvalCard } from "./rust";
import type * as Wire from "./wire";

export interface DiffLine {
  sign: " " | "-" | "+";
  text: string;
}

export interface ApprovalCard {
  kind: ToolKind;
  tool: string;
  /** What the call is for, else its file's name, else the tool. */
  title: string;
  code: string | null;
  /** The command's first lines, when it has more than a folded card shows. */
  code_folded: string | null;
  path: string | null;
  diff: DiffLine[];
  /** How many of `diff` show before the card is opened. */
  diff_folded: number;
  /** The call's other arguments, `name: value` a line each. */
  args: string | null;
  /** Its first lines, as `code_folded`. */
  args_folded: string | null;
  /** Some of the call is not on the card: what it says of that, and what its Allow asks first. */
  partial: { note: string; confirm: string } | null;
  /** The plan it asks to approve, whole, in Markdown; its card shows this and no call. */
  plan: string | null;
  reason: string | null;
  /** The subagent whose call asks, by its task. */
  agent: string | null;
  /** Its dialog is open; its buttons answer it, unless `note` says only the terminal does. */
  open: boolean;
  /** How it ended, as the folded line says. */
  outcome: string | null;
  /** How it can still be answered, or why not, once its buttons went without an answer from here. */
  note: string | null;
}

const cards = new WeakMap<Wire.Approval, ApprovalCard | undefined>();

/** The card of a message's permission dialog; undefined for any other message. */
export function cardOf(approval: Wire.Approval | undefined): ApprovalCard | undefined {
  if (!approval) return undefined;
  if (!cards.has(approval)) {
    const json = approvalCard(JSON.stringify(approval));
    cards.set(approval, json ? (JSON.parse(json) as ApprovalCard) : undefined);
  }
  return cards.get(approval);
}

/** How a question or approval can still be answered, or why not; undefined while it can be answered now. */
export function answerableNote(answerable: Wire.Answerable | undefined): string | undefined {
  return answerable ? (kitAnswerableNote(JSON.stringify(answerable)) ?? undefined) : undefined;
}

/** How the chat of an agent that waits on an approval says so, where only its terminal answers: `told` by a card, else `untold`; undefined while a card here takes the answer. */
export function terminalApproval(messages: Message[], answers: (message: Message) => boolean): "told" | "untold" | undefined {
  const open = messages.filter((m) => m.approval && !m.approval.decision);
  if (open.some(answers)) return undefined;
  return open.some((m) => m.approval?.terminal) ? "told" : "untold";
}

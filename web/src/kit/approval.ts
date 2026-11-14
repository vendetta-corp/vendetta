// A provider's permission dialog as the chat's card shows it, from the shared kit.
import type { Message, ToolKind } from "./models";
import { approvalCard, approvalGroupPlaces } from "./rust";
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
  reason: string | null;
  /** The owner can still answer it. */
  open: boolean;
  /** How it ended, as the folded line says. */
  outcome: string | null;
}

export type GroupPlace = "none" | "alone" | "first" | "middle" | "last";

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

/** Where each message sits among the approvals next to it. */
export function groupPlaces(messages: Pick<Message, "approval">[]): GroupPlace[] {
  return approvalGroupPlaces(Uint8Array.from(messages, (m) => (m.approval ? 1 : 0))) as GroupPlace[];
}

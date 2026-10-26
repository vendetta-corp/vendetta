// Native views of the router's question menus, as the server describes them.
import type { Choice, Message } from "./models";
import type * as Wire from "./wire";

export interface QuestionOption {
  number: number;
  label: string;
  detail?: string;
  recommended: boolean;
  selected: boolean;
  button: Choice;
}

export interface QuestionCard {
  step?: number;
  steps?: number;
  review: boolean;
  prompt: string;
  multi: boolean;
  freeform: boolean;
  options: QuestionOption[];
  /** Custom, note, done, back, submit, and cancel, in the router's order. */
  actions: Choice[];
  extras: string[];
  /** Choosing an option submits immediately (single question, single choice). */
  submitsOnPick: boolean;
}

/** A question message's card; undefined when it has none or its buttons are gone. */
export function questionCard(message: Message): QuestionCard | undefined {
  const card = message.question;
  if (!card || !message.buttons.length) return undefined;
  return {
    step: card.step,
    steps: card.steps,
    review: card.review,
    prompt: card.prompt,
    multi: card.multi,
    freeform: card.freeform,
    options: card.options.map((option) => ({
      number: option.number,
      label: option.label,
      detail: option.detail,
      recommended: option.recommended,
      selected: option.selected,
      button: { text: String(option.number), data: option.data },
    })),
    actions: card.actions,
    extras: card.extras,
    submitsOnPick: card.submits_on_pick,
  };
}

export type Plan = Wire.Plan;

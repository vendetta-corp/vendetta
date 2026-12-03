// Native views of the router's question menus, as the server describes them.
import type { Choice, Message } from "./models";
import { questionShowsButtons } from "./rust";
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

/**
 * Whether a question's or approval's buttons show: it has some, its agent
 * takes an answer from here now, and this person may give it. In another
 * person's chat (`shared`) questions are answered while the sharer answers;
 * approvals stay the sharer's.
 */
export function showsButtons(message: Pick<Message, "buttons" | "question" | "approval">, shared: Wire.SharedFrom | undefined): boolean {
  const approval = !!message.approval;
  const answerable = approval ? message.approval?.answerable : message.question?.answerable;
  return questionShowsButtons(message.buttons.length > 0, answerable ? JSON.stringify(answerable) : undefined, shared ? shared.state === "linked" : undefined, approval);
}

/** A question menu that takes no more answers: its card stays, without buttons. */
export function isResolvedMenu(message: Message): boolean {
  return !!message.question && (message.question.resolved === true || message.buttons.length === 0);
}

/** What a resolved question's line names: its first question's header or first line. */
export function questionTitle(run: Message[]): string {
  const page = run.find((m) => m.question && !m.question.review)?.question;
  if (!page) return "Review answers";
  return page.prompt.split("\n").find((line) => line.trim())?.trim() ?? "Question";
}

/** How many questions the menus asked together. */
export function questionCount(run: Message[]): number {
  return Math.max(1, ...run.map((m) => m.question?.steps ?? 1));
}

/** A page of a resolved question as it was last shown, with the owner's replies while it showed. */
export interface AskedPage {
  page: Wire.Question;
  replies: Message[];
}

/**
 * The pages of a resolved question, one per question in order, each as last
 * shown, with the owner's typed replies made while it showed. The review page
 * shows only when it is all there is: the answer's card says the rest.
 */
export function askedPages(run: Message[]): AskedPage[] {
  const pages = new Map<string, AskedPage>();
  let current: AskedPage | undefined;
  for (const message of run) {
    const card = message.question;
    if (card) {
      const key = card.review ? "review" : String(card.step ?? card.prompt);
      const replies = pages.get(key)?.replies ?? [];
      pages.delete(key);
      current = { page: card, replies };
      pages.set(key, current);
    } else if (message.from === "owner" && current) current.replies.push(message);
  }
  const asked = [...pages.values()].sort((a, b) => (a.page.step ?? Number.MAX_SAFE_INTEGER) - (b.page.step ?? Number.MAX_SAFE_INTEGER));
  const questions = asked.filter((p) => !p.page.review);
  if (!questions.length) return asked;
  // Replies made on the review page belong with the last question.
  const review = asked.find((p) => p.page.review);
  if (review?.replies.length) questions[questions.length - 1].replies.push(...review.replies);
  return questions;
}

// Native views of the router's question menus, as the server describes them.
import type { Answered, Choice, Message, Resolution } from "./models";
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

/** A question menu that takes no more answers: its card stays, without buttons. */
export function isResolvedMenu(message: Message): boolean {
  return !!message.question && (message.question.resolved === true || message.buttons.length === 0);
}

/** The router's request for a typed custom answer or note, which only questions make. */
function isReplyPrompt(message: Message): boolean {
  return message.from === "agent" && message.replyPrompt && !message.question && message.buttons.length === 0;
}

/** Whether a receipt answers the question these menus asked: its review page, or one of its questions. */
function answers(run: Message[], answered: Answered): boolean {
  if (!answered.items.length) return true;
  return run.some((m) => {
    const card = m.question;
    if (!card) return false;
    const prompt = card.prompt.trim();
    return card.review || answered.items.some((item) => prompt.endsWith(item.question.trim()));
  });
}

/**
 * How the question of these resolved menus ended, from the messages after them:
 * the receipt of its answer says answered or cancelled. A live menu first, a
 * receipt for another question, or none at all means it was resolved otherwise.
 */
export function resolutionOf(run: Message[], after: Message[]): Resolution {
  for (const message of after) {
    if (message.answered) return answers(run, message.answered) ? (message.answered.cancelled ? "cancelled" : "answered") : "resolved";
    if (message.question && !isResolvedMenu(message)) return "resolved";
  }
  return "resolved";
}

/**
 * Resolved question menus read as one: each run of them becomes one message,
 * the first's, with every page, the router's reply prompts between them, and
 * the owner's replies to those in `questionRun`, and how the question ended in
 * `resolution`. Prompts and replies after the last page join only when the
 * receipt of the answer follows them. A receipt right after the run that
 * answers it stands for the whole run: the receipt, carrying the run.
 */
export function groupingQuestions(messages: Message[]): Message[] {
  if (!messages.some(isResolvedMenu)) return messages;
  const grouped: Message[] = [];
  let i = 0;
  while (i < messages.length) {
    if (!isResolvedMenu(messages[i])) {
      grouped.push(messages[i++]);
      continue;
    }
    const ids = new Set([messages[i].id]);
    let end = i + 1;
    let j = i + 1;
    while (j < messages.length) {
      const m = messages[j];
      if (isResolvedMenu(m)) end = j + 1;
      else if (!isReplyPrompt(m) && !(m.from === "owner" && m.replyTo && ids.has(m.replyTo))) break;
      ids.add(m.id);
      j++;
    }
    if (j > end && messages[j]?.answered) end = j;
    const run = messages.slice(i, end);
    const menus = run.filter(isResolvedMenu);
    const resolution = resolutionOf(run, messages.slice(end));
    // The receipt of its answer right after stands for the menus, and opens to them.
    const receipt = messages[end];
    if (receipt?.answered && resolution !== "resolved") {
      grouped.push({ ...receipt, questionRun: run, resolution });
      i = end + 1;
      continue;
    }
    grouped.push({
      ...run[0],
      ts: run[run.length - 1].ts,
      text: menus.map((m) => m.text).join("\n\n"),
      buttons: [],
      questionRun: run,
      resolution,
    });
    i = end;
  }
  return grouped;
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

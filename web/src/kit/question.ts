// Native views of the router's question menus and other button rows.
import type { Choice, Message } from "./models";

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
}

const SINGLE = "Choose one option.";
const MULTIPLE = "Choose any options, then Done (none is allowed).";
const CUSTOM = "Use Other / custom to reply with your answer.";

function progress(line: string): [number, number] | undefined {
  const parts = line.split(" ");
  if (parts.length !== 4 || parts[0] !== "Question" || parts[2] !== "of") return undefined;
  const step = Number(parts[1]);
  const steps = Number(parts[3]);
  return Number.isInteger(step) && Number.isInteger(steps) ? [step, steps] : undefined;
}

function numbered(line: string): [number, string] | undefined {
  const match = /^(\d+)\. (.*)$/.exec(line);
  if (!match) return undefined;
  const n = Number(match[1]);
  return n > 0 ? [n, match[2]] : undefined;
}

/** Parse a question message; undefined when it is not a recognizable menu. */
export function questionCard(message: Message): QuestionCard | undefined {
  if (!message.buttons.length) return undefined;
  const buttons = message.buttons.flat();
  if (!buttons.some((b) => b.data.startsWith("q:"))) return undefined;
  const lines = message.text.split("\n");
  while (lines.length && !lines[lines.length - 1]) lines.pop();
  const first = lines.shift();
  if (first === undefined) return undefined;
  const review = first === "Review answers";
  const match = progress(first);
  if (!match && !review) return undefined;
  const picks = new Map<number, Choice>();
  for (const button of buttons) {
    if (!button.data.includes(":pick-")) continue;
    const n = Number(button.text);
    if (Number.isInteger(n) && !picks.has(n)) picks.set(n, button);
  }
  const card: QuestionCard = {
    step: match?.[0],
    steps: match?.[1],
    review,
    prompt: "",
    multi: lines.includes(MULTIPLE),
    freeform: lines.includes(CUSTOM),
    options: [],
    actions: buttons.filter((b) => !b.data.includes(":pick-")),
    extras: [],
  };
  const prompt: string[] = [];
  let reachedOptions = false;
  let index = 0;
  while (index < lines.length) {
    const line = lines[index];
    const item = review ? undefined : numbered(line);
    const button = item && picks.get(item[0]);
    if (item && button) {
      reachedOptions = true;
      let label = item[1];
      let selected = false;
      let recommended = false;
      if (label.endsWith(" (selected)")) {
        selected = true;
        label = label.slice(0, -" (selected)".length);
      }
      if (label.endsWith(" (recommended)")) {
        recommended = true;
        label = label.slice(0, -" (recommended)".length);
      }
      const detail: string[] = [];
      index++;
      while (index < lines.length && lines[index] && !numbered(lines[index])) detail.push(lines[index++]);
      card.options.push({ number: item[0], label, detail: detail.length ? detail.join("\n") : undefined, recommended, selected, button });
      continue;
    }
    if (line === SINGLE || line === MULTIPLE || line === CUSTOM) reachedOptions = true;
    else if (line.startsWith("Custom answer: ") || line.startsWith("Note")) card.extras.push(line);
    else if (!reachedOptions || review) prompt.push(line);
    index++;
  }
  card.prompt = prompt.join("\n").trim();
  if (!review && !card.options.length && !card.freeform) return undefined;
  return card;
}

/** Whether choosing an option submits immediately (single question, single choice). */
export const submitsOnPick = (card: QuestionCard) => !card.multi && card.steps === 1;

export type ChoiceRole = "destructive" | "cancel" | "normal";

/** Generic Yes/No and wizard buttons outside question menus. */
export function choiceRole(button: Choice): ChoiceRole {
  const text = button.text.toLowerCase();
  if (button.data.startsWith("x:") && button.data.endsWith(":yes")) return "destructive";
  if (text === "cancel" || text === "no" || button.data.endsWith(":no")) return "cancel";
  return "normal";
}

/** The router's plan footer ("Todo — 1/3 done", then ✓ ▶ ○ items) as data. */
export interface PlanSummary {
  title: string;
  items: { id: number; title: string; status: "done" | "active" | "pending" }[];
}

const MARKERS: [string, PlanSummary["items"][number]["status"]][] = [
  ["✓", "done"],
  ["✔", "done"],
  ["▶", "active"],
  ["►", "active"],
  ["○", "pending"],
  ["◦", "pending"],
  ["•", "pending"],
];

export function planSummary(text: string): PlanSummary | undefined {
  let title: string | undefined;
  const items: PlanSummary["items"] = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    // Rules drawn with box or dash characters separate the plan from the text above.
    if (!line || [...line].every((c) => "─—–-_━=".includes(c))) continue;
    const marker = MARKERS.find(([m]) => line.startsWith(m));
    if (marker) items.push({ id: items.length, title: line.slice(marker[0].length).trim(), status: marker[1] });
    else if (title === undefined && !items.length) title = line;
    else return undefined;
  }
  if (!items.length) return undefined;
  return { title: title ? title.split(" — ")[0] : "Plan", items };
}

export const planDone = (plan: PlanSummary) => plan.items.filter((i) => i.status === "done").length;
